//! File content on disk.
//!
//! Below the storage root:
//!
//! ```text
//! users/<owner id>/files/<storage key>             finished files, as in the FastAPI version
//! users/<owner id>/files/.<storage key>.staging    a file being put together
//! .uploads/<upload id>/<chunk number>.part         chunks that were acknowledged
//! .uploads/<upload id>/<chunk number>.<random>.tmp a chunk being received
//! .ar3mis-storage                                  which database this storage belongs to
//! ```
//!
//! Content is always written under a temporary name, synced to the disk and then
//! renamed, and the directory is synced as well. After a crash or power cut a final
//! name therefore either has its complete content or does not exist.
//!
//! Names given by users never become part of a path.

use std::{
    fs::File,
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use rustix::fs::Access;
use sha2::{Digest, Sha256};
use tokio::{
    io::AsyncWriteExt,
    sync::{Mutex, OwnedSemaphorePermit, Semaphore},
};
use uuid::Uuid;

const UPLOADS_DIR: &str = ".uploads";
const USERS_DIR: &str = "users";
const MARKER_FILE: &str = ".ar3mis-storage";

/// How long a client may pause in the middle of a chunk.
const STALLED_AFTER: Duration = Duration::from_secs(30);
/// How long the result of a health check is reused.
const PROBE_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct Storage(Arc<Inner>);

struct Inner {
    root: PathBuf,
    /// Bytes that must stay free on the disk.
    min_free: u64,
    chunk_permits: Arc<Semaphore>,
    assembly_permits: Arc<Semaphore>,
    last_probe: Mutex<Option<(Instant, bool)>>,
}

/// A chunk that was acknowledged earlier, according to the database.
#[derive(Debug, Clone)]
pub struct StoredChunk {
    pub number: i64,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ReceiveError {
    #[error("the chunk is longer than expected")]
    TooLong,
    #[error("the chunk ended after {0} bytes")]
    TooShort(u64),
    #[error("the connection was interrupted")]
    Interrupted,
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum AssembleError {
    /// These chunks are missing on the disk or differ from what was acknowledged.
    #[error("chunks {0:?} are damaged")]
    Damaged(Vec<i64>),
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl Storage {
    /// Only looks. If the root is missing, the disk is most likely not mounted, and
    /// creating it would fill the system disk instead.
    pub fn open(root: &Path, min_free: u64, max_concurrent_chunks: usize) -> io::Result<Self> {
        if !root.is_dir() {
            return Err(io::Error::new(
                ErrorKind::NotFound,
                format!(
                    "{} does not exist or is not a directory. Is the disk mounted?",
                    root.display()
                ),
            ));
        }
        Ok(Self(Arc::new(Inner {
            root: root.to_path_buf(),
            min_free,
            chunk_permits: Arc::new(Semaphore::new(max_concurrent_chunks)),
            // Putting a file together keeps a disk and a CPU core busy.
            assembly_permits: Arc::new(Semaphore::new(2)),
            last_probe: Mutex::new(None),
        })))
    }

    /// Creates the directories everything else expects. Call it once it is certain that
    /// this is the right place.
    pub fn prepare(&self) -> io::Result<()> {
        ensure_dir(&self.0.root, UPLOADS_DIR)?;
        ensure_dir(&self.0.root, USERS_DIR)
    }

    pub fn root(&self) -> &Path {
        &self.0.root
    }

    // Paths ---------------------------------------------------------------------------

    /// Where the content of a file is. Keys are random IDs, but they come from the
    /// database, which may have been imported, so they are checked before use.
    pub fn object_path(&self, owner_id: i64, storage_key: &str) -> io::Result<PathBuf> {
        let safe = !storage_key.is_empty()
            && storage_key.len() <= 200
            && storage_key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !safe {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "a storage key has an invalid format",
            ));
        }
        Ok(self.files_dir(owner_id).join(storage_key))
    }

    fn files_dir(&self, owner_id: i64) -> PathBuf {
        self.0
            .root
            .join(USERS_DIR)
            .join(owner_id.to_string())
            .join("files")
    }

    fn upload_dir(&self, upload_id: Uuid) -> PathBuf {
        self.0.root.join(UPLOADS_DIR).join(upload_id.to_string())
    }

    // Limits --------------------------------------------------------------------------

    pub async fn chunk_permit(&self) -> io::Result<OwnedSemaphorePermit> {
        self.0
            .chunk_permits
            .clone()
            .acquire_owned()
            .await
            .map_err(io::Error::other)
    }

    /// `None` if it takes longer than `patience`.
    pub async fn assembly_permit(&self, patience: Duration) -> Option<OwnedSemaphorePermit> {
        tokio::time::timeout(patience, self.0.assembly_permits.clone().acquire_owned())
            .await
            .ok()?
            .ok()
    }

    /// Bytes that can still be stored without using up the reserve.
    pub async fn available_bytes(&self) -> io::Result<u64> {
        let root = self.0.root.clone();
        let free = blocking(move || {
            let stats = rustix::fs::statvfs(&root)?;
            Ok(stats.f_bavail.saturating_mul(stats.f_frsize))
        });
        Ok(free.await?.saturating_sub(self.0.min_free))
    }

    // Chunks --------------------------------------------------------------------------

    /// Writes the body of a request to a temporary file, using little memory whatever
    /// the size. The result is not part of the upload until it is published.
    pub async fn receive_chunk<S, E>(
        &self,
        upload_id: Uuid,
        number: i64,
        expected_size: u64,
        body: &mut S,
    ) -> Result<ReceivedFile, ReceiveError>
    where
        S: Stream<Item = Result<Bytes, E>> + Unpin,
    {
        let dir = self.upload_dir(upload_id);
        let uploads = self.0.root.join(UPLOADS_DIR);
        blocking(move || ensure_dir(&uploads, &upload_id.to_string())).await?;

        let temporary =
            TemporaryFile(dir.join(format!("{number}.{}.tmp", Uuid::new_v4().simple())));
        let file = tokio::fs::File::create(&temporary.0).await?;
        let mut writer = tokio::io::BufWriter::with_capacity(256 * 1024, file);
        let mut hasher = Sha256::new();
        let mut size = 0u64;
        loop {
            let frame = match tokio::time::timeout(STALLED_AFTER, body.next()).await {
                Ok(Some(Ok(frame))) => frame,
                Ok(None) => break,
                Ok(Some(Err(_))) | Err(_) => return Err(ReceiveError::Interrupted),
            };
            size += frame.len() as u64;
            if size > expected_size {
                return Err(ReceiveError::TooLong);
            }
            hasher.update(&frame);
            writer.write_all(&frame).await?;
        }
        if size < expected_size {
            return Err(ReceiveError::TooShort(size));
        }
        writer.flush().await?;
        writer.get_ref().sync_all().await?;

        Ok(ReceivedFile {
            temporary,
            destination: dir.join(format!("{number}.part")),
            sha256: format!("{:x}", hasher.finalize()),
        })
    }

    /// Removes the chunks of an upload that was finished or given up.
    pub async fn remove_upload(&self, upload_id: Uuid) -> io::Result<()> {
        let dir = self.upload_dir(upload_id);
        blocking(move || ignore_missing(std::fs::remove_dir_all(dir))).await
    }

    /// Uploads that have a directory, whether or not the database knows them.
    pub async fn uploads_on_disk(&self) -> io::Result<Vec<Uuid>> {
        let dir = self.0.root.join(UPLOADS_DIR);
        blocking(move || {
            let mut uploads = Vec::new();
            for entry in std::fs::read_dir(dir)? {
                if let Some(id) = entry?
                    .file_name()
                    .to_str()
                    .and_then(|name| name.parse().ok())
                {
                    uploads.push(id);
                }
            }
            Ok(uploads)
        })
        .await
    }

    // Finished files ------------------------------------------------------------------

    /// Copies all chunks in order into one file next to its final place, checking each
    /// of them against what was acknowledged. Nothing is visible until it is published.
    pub async fn assemble(
        &self,
        upload_id: Uuid,
        chunks: Vec<StoredChunk>,
        owner_id: i64,
        storage_key: &str,
    ) -> Result<ReceivedFile, AssembleError> {
        let destination = self.object_path(owner_id, storage_key)?;
        let temporary = TemporaryFile(self.staging_path(owner_id, storage_key));
        let upload_dir = self.upload_dir(upload_id);
        let users = self.0.root.join(USERS_DIR);
        let owner = owner_id.to_string();

        let task = tokio::task::spawn_blocking(move || {
            ensure_dir(&users, &owner)?;
            ensure_dir(&users.join(&owner), "files")?;

            let mut output = File::create(&temporary.0)?;
            let mut whole = Sha256::new();
            let mut damaged = Vec::new();
            let mut buffer = vec![0u8; 1024 * 1024];
            for chunk in &chunks {
                let mut input = match File::open(upload_dir.join(format!("{}.part", chunk.number)))
                {
                    Ok(file) => file,
                    Err(error) if error.kind() == ErrorKind::NotFound => {
                        damaged.push(chunk.number);
                        continue;
                    }
                    Err(error) => return Err(error.into()),
                };
                let mut part = Sha256::new();
                let mut size = 0u64;
                loop {
                    let count = input.read(&mut buffer)?;
                    if count == 0 {
                        break;
                    }
                    size += count as u64;
                    part.update(&buffer[..count]);
                    // Once something is damaged, only the other chunks are still checked.
                    if damaged.is_empty() && size <= chunk.size {
                        whole.update(&buffer[..count]);
                        output.write_all(&buffer[..count])?;
                    }
                }
                if size != chunk.size || format!("{:x}", part.finalize()) != chunk.sha256 {
                    damaged.push(chunk.number);
                }
            }
            if !damaged.is_empty() {
                return Err(AssembleError::Damaged(damaged));
            }
            output.sync_all()?;
            let expected: u64 = chunks.iter().map(|chunk| chunk.size).sum();
            if output.metadata()?.len() != expected {
                return Err(io::Error::other("the disk did not store the whole file").into());
            }
            Ok(ReceivedFile {
                temporary,
                destination,
                sha256: format!("{:x}", whole.finalize()),
            })
        });
        task.await.map_err(io::Error::other)?
    }

    /// Every finished file on the disk as owner ID and storage key, for comparing it with
    /// the database. Entries that do not follow the layout are left out.
    pub async fn objects_on_disk(&self) -> io::Result<Vec<(i64, String)>> {
        let users = self.0.root.join(USERS_DIR);
        blocking(move || {
            let mut objects = Vec::new();
            for (owner_id, files) in user_dirs(&users)? {
                let files = match std::fs::read_dir(files.join("files")) {
                    Ok(files) => files,
                    Err(error) if error.kind() == ErrorKind::NotFound => continue,
                    Err(error) => return Err(error),
                };
                for file in files {
                    if let Ok(name) = file?.file_name().into_string() {
                        if !name.starts_with('.') {
                            objects.push((owner_id, name));
                        }
                    }
                }
            }
            Ok(objects)
        })
        .await
    }

    /// Size of a finished file, or `None` if it is missing. Fails if it cannot be read.
    pub async fn object_size(&self, owner_id: i64, storage_key: &str) -> io::Result<Option<u64>> {
        let path = self.object_path(owner_id, storage_key)?;
        blocking(move || match File::open(path) {
            Ok(file) => Ok(Some(file.metadata()?.len())),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        })
        .await
    }

    /// Existing directories in which this process cannot store files. They usually belong
    /// to another system user, for example because the former version ran as root.
    pub async fn unusable_dirs(&self) -> io::Result<Vec<String>> {
        let root = self.0.root.clone();
        blocking(move || {
            let mut dirs = vec![root.clone(), root.join(UPLOADS_DIR), root.join(USERS_DIR)];
            for (_, user) in user_dirs(&root.join(USERS_DIR)).unwrap_or_default() {
                dirs.push(user.join("files"));
                dirs.push(user);
            }
            let mut unusable: Vec<String> = dirs
                .into_iter()
                .filter(|dir| {
                    let access = Access::READ_OK | Access::WRITE_OK | Access::EXEC_OK;
                    dir.exists() && rustix::fs::access(dir, access).is_err()
                })
                .map(|dir| dir.display().to_string())
                .collect();
            unusable.sort();
            Ok(unusable)
        })
        .await
    }

    pub async fn object_sha256(&self, owner_id: i64, storage_key: &str) -> io::Result<String> {
        let path = self.object_path(owner_id, storage_key)?;
        blocking(move || {
            let mut file = File::open(path)?;
            let mut hasher = Sha256::new();
            let mut buffer = vec![0u8; 1024 * 1024];
            loop {
                match file.read(&mut buffer)? {
                    0 => return Ok(format!("{:x}", hasher.finalize())),
                    count => hasher.update(&buffer[..count]),
                }
            }
        })
        .await
    }

    fn staging_path(&self, owner_id: i64, storage_key: &str) -> PathBuf {
        self.files_dir(owner_id)
            .join(format!(".{storage_key}.staging"))
    }

    /// Also removes what an interrupted upload left under this key. Succeeds if there is
    /// nothing to remove.
    pub async fn delete_object(&self, owner_id: i64, storage_key: &str) -> io::Result<()> {
        let object = self.object_path(owner_id, storage_key)?;
        let staging = self.staging_path(owner_id, storage_key);
        blocking(move || {
            ignore_missing(std::fs::remove_file(staging))?;
            ignore_missing(std::fs::remove_file(object))
        })
        .await
    }

    // Which storage is this? ------------------------------------------------------------

    pub fn read_marker(&self) -> io::Result<Option<String>> {
        match std::fs::read_to_string(self.0.root.join(MARKER_FILE)) {
            Ok(id) => Ok(Some(id.trim().to_string())),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn write_marker(&self, storage_id: &str) -> io::Result<()> {
        let temporary = TemporaryFile(self.0.root.join(format!("{MARKER_FILE}.tmp")));
        let mut file = File::create(&temporary.0)?;
        writeln!(file, "{storage_id}")?;
        file.sync_all()?;
        std::fs::rename(&temporary.0, self.0.root.join(MARKER_FILE))?;
        sync_dir(&self.0.root)
    }

    /// Whether data can really be stored right now, for health checks. Writes at most
    /// once every few seconds, however often it is asked.
    pub async fn is_writable(&self) -> bool {
        let mut last = self.0.last_probe.lock().await;
        if let Some((_, result)) = last.filter(|(at, _)| at.elapsed() < PROBE_INTERVAL) {
            return result;
        }
        let root = self.0.root.clone();
        let result = blocking(move || {
            // Missing if the disk was unmounted while running.
            root.join(MARKER_FILE).metadata()?;
            let probe = TemporaryFile(root.join(UPLOADS_DIR).join(".probe"));
            let mut file = File::create(&probe.0)?;
            file.write_all(b"ok")?;
            file.sync_all()
        });
        let writable = match result.await {
            Ok(()) => true,
            Err(error) => {
                tracing::error!(%error, "the storage directory is not writable");
                false
            }
        };
        *last = Some((Instant::now(), writable));
        writable
    }
}

/// Complete and synced content that does not have its final name yet. Dropping it
/// removes it.
pub struct ReceivedFile {
    temporary: TemporaryFile,
    destination: PathBuf,
    pub sha256: String,
}

impl ReceivedFile {
    pub async fn publish(self) -> io::Result<()> {
        blocking(move || {
            std::fs::rename(&self.temporary.0, &self.destination)?;
            sync_dir(
                self.destination
                    .parent()
                    .expect("destinations are inside a directory"),
            )
        })
        .await
    }
}

/// Removes the file when dropped, unless it was renamed by then.
struct TemporaryFile(PathBuf);

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        if let Err(error) = ignore_missing(std::fs::remove_file(&self.0)) {
            tracing::warn!(%error, "cannot remove a temporary file");
        }
    }
}

/// The command that makes a directory usable for the user this process runs as.
pub fn sudo_chown(dir: impl std::fmt::Display) -> String {
    let (user, group) = (
        rustix::process::geteuid().as_raw(),
        rustix::process::getegid().as_raw(),
    );
    format!("sudo chown -R {user}:{group} {dir}")
}

/// The directories below `users/` that are named after the ID of an account.
fn user_dirs(users: &Path) -> io::Result<Vec<(i64, PathBuf)>> {
    let entries = match std::fs::read_dir(users) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry?;
        if let Some(id) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        {
            dirs.push((id, entry.path()));
        }
    }
    Ok(dirs)
}

/// Creates one directory and never its parents: if those are missing, the disk is gone.
fn ensure_dir(parent: &Path, name: &str) -> io::Result<()> {
    match std::fs::create_dir(parent.join(name)) {
        Ok(()) => sync_dir(parent),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

/// Makes renames and new entries in a directory survive a power cut.
fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(io::Error::other)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::convert::Infallible;

    const OWNER: i64 = 5;

    fn storage() -> (tempfile::TempDir, Storage) {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path(), 0, 4).unwrap();
        storage.prepare().unwrap();
        (dir, storage)
    }

    fn body(parts: &[&'static [u8]]) -> impl Stream<Item = Result<Bytes, Infallible>> + Unpin {
        futures_util::stream::iter(
            parts
                .iter()
                .map(|part| Ok(Bytes::from_static(part)))
                .collect::<Vec<_>>(),
        )
    }

    async fn store(
        storage: &Storage,
        upload: Uuid,
        number: i64,
        data: &'static [u8],
    ) -> StoredChunk {
        let chunk = storage
            .receive_chunk(upload, number, data.len() as u64, &mut body(&[data]))
            .await
            .unwrap();
        let sha256 = chunk.sha256.clone();
        chunk.publish().await.unwrap();
        StoredChunk {
            number,
            size: data.len() as u64,
            sha256,
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn chunks_become_one_file() {
        let (_dir, storage) = storage();
        let upload = Uuid::new_v4();
        let second = store(&storage, upload, 2, b"world").await;
        let first = store(&storage, upload, 1, b"hello ").await;

        let staged = storage
            .assemble(upload, vec![first, second], OWNER, "key")
            .await
            .unwrap();
        assert_eq!(
            staged.sha256,
            format!("{:x}", Sha256::digest(b"hello world"))
        );
        let path = storage.object_path(OWNER, "key").unwrap();
        assert!(!path.exists(), "visible before it was published");
        staged.publish().await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"hello world");
        assert_eq!(names(path.parent().unwrap()), ["key"]);

        storage.remove_upload(upload).await.unwrap();
        storage.remove_upload(upload).await.unwrap();
        assert!(storage.uploads_on_disk().await.unwrap().is_empty());
        storage.delete_object(OWNER, "key").await.unwrap();
        storage.delete_object(OWNER, "key").await.unwrap();
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn chunks_of_the_wrong_size_leave_nothing_behind() {
        let (_dir, storage) = storage();
        let upload = Uuid::new_v4();
        let mut long = body(&[b"abc", b"def"]);
        assert!(matches!(
            storage.receive_chunk(upload, 1, 5, &mut long).await,
            Err(ReceiveError::TooLong)
        ));
        let mut short = body(&[b"abc"]);
        assert!(matches!(
            storage.receive_chunk(upload, 1, 5, &mut short).await,
            Err(ReceiveError::TooShort(3))
        ));
        let mut broken =
            futures_util::stream::iter([Ok(Bytes::from_static(b"abc")), Err("connection reset")]);
        assert!(matches!(
            storage.receive_chunk(upload, 1, 5, &mut broken).await,
            Err(ReceiveError::Interrupted)
        ));
        // Received completely, but never published.
        drop(
            storage
                .receive_chunk(upload, 1, 3, &mut body(&[b"abc"]))
                .await
                .unwrap(),
        );
        assert!(names(&storage.upload_dir(upload)).is_empty());
    }

    #[tokio::test]
    async fn damaged_and_missing_chunks_are_all_named() {
        let (_dir, storage) = storage();
        let upload = Uuid::new_v4();
        let mut chunks = Vec::new();
        for number in 1..=4 {
            chunks.push(store(&storage, upload, number, b"data").await);
        }
        std::fs::remove_file(storage.upload_dir(upload).join("2.part")).unwrap();
        std::fs::write(storage.upload_dir(upload).join("3.part"), b"dat").unwrap();
        std::fs::write(storage.upload_dir(upload).join("4.part"), b"tada").unwrap();
        match storage.assemble(upload, chunks, OWNER, "key").await {
            Err(AssembleError::Damaged(numbers)) => assert_eq!(numbers, [2, 3, 4]),
            _ => panic!("damage was not noticed"),
        }
        assert!(names(&storage.files_dir(OWNER)).is_empty());
    }

    #[tokio::test]
    async fn empty_file() {
        let (_dir, storage) = storage();
        let staged = storage
            .assemble(Uuid::new_v4(), vec![], OWNER, "empty")
            .await
            .unwrap();
        assert_eq!(
            staged.sha256,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        staged.publish().await.unwrap();
        assert_eq!(
            storage
                .object_path(OWNER, "empty")
                .unwrap()
                .metadata()
                .unwrap()
                .len(),
            0
        );
    }

    #[test]
    fn keys_cannot_leave_the_directory() {
        let (_dir, storage) = storage();
        assert!(storage
            .object_path(1, "0b1c2d3e-aaaa-bbbb-cccc-0123456789ab")
            .is_ok());
        for key in ["", "..", "../../etc/passwd", "a/b", ".hidden", "nul\0", "ü"] {
            assert!(storage.object_path(1, key).is_err(), "{key:?}");
        }
    }

    #[tokio::test]
    async fn unmounted_disk_is_not_written_to() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Storage::open(&dir.path().join("missing"), 0, 1).is_err());
        assert!(!dir.path().join("missing").exists());

        let storage = Storage::open(dir.path(), 0, 1).unwrap();
        assert!(
            names(dir.path()).is_empty(),
            "looking must not change anything"
        );
        storage.prepare().unwrap();
        storage.write_marker("id").unwrap();
        assert_eq!(storage.read_marker().unwrap().as_deref(), Some("id"));
        assert!(storage.is_writable().await);
        // What remains after unmounting is the empty mount point.
        for name in names(dir.path()) {
            let path = dir.path().join(name);
            if path.is_dir() {
                std::fs::remove_dir_all(path).unwrap();
            } else {
                std::fs::remove_file(path).unwrap();
            }
        }
        *storage.0.last_probe.lock().await = None;
        assert!(!storage.is_writable().await);
        assert!(storage
            .receive_chunk(Uuid::new_v4(), 1, 3, &mut body(&[b"abc"]))
            .await
            .is_err());
        assert!(storage
            .assemble(Uuid::new_v4(), vec![], OWNER, "key")
            .await
            .is_err());
        assert!(names(dir.path()).is_empty());
    }
}
