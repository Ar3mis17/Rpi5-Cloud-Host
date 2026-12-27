//! Sends files to the server, piece by piece.
//!
//! The server decides about the size of the pieces and confirms every one that it has
//! stored. Progress is what it has confirmed. An upload can be paused, survives a lost
//! connection and a restart of the server, and can even be continued after the page was
//! closed, if the user chooses the same file again.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    future::Future,
    rc::Rc,
    time::Duration,
};

use futures_util::future::{AbortHandle, Abortable};
use gloo_timers::future::sleep;
use leptos::{
    ev,
    prelude::*,
    task::{spawn_local, spawn_local_scoped_with_cancellation},
};
use send_wrapper::SendWrapper;
use shared::{
    chunk_range, error_code, FileEntry, NameConflict, UploadCompleteRequest, UploadInitiateRequest,
    UploadState, UploadStatusResponse, Validate,
};
use uuid::Uuid;
use web_sys::{Blob, File};

use crate::{
    api::{Api, ApiError, ApiResult, LOCAL, UNREACHABLE},
    device, format,
    ui::Toasts,
};

/// More at the same time would not be faster, only harder to follow.
const PARALLEL_UPLOADS: usize = 2;
/// Seconds to wait before trying again when the server cannot be reached. After the last
/// one, the user has to decide.
const RETRY_DELAYS: [u32; 9] = [1, 2, 4, 8, 15, 30, 30, 30, 30];
/// Error code for a file with another content than what the server already has.
const OTHER_CONTENT: &str = "OTHER_CONTENT";

#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    Waiting,
    Sending,
    /// The connection is lost. It is tried again automatically.
    Reconnecting,
    /// Comparing a file that was chosen again with what the server already has.
    Comparing,
    /// Everything is sent and the server puts it together.
    Finishing,
    Paused,
    /// Left over from an earlier visit. Browsers do not keep access to files.
    NeedsFile,
    /// There is already an item with this name in the folder.
    NameTaken,
    /// The folder was deleted in the meantime.
    FolderGone,
    Failed(String),
    /// Stored, and can be downloaded.
    Stored,
}

impl Phase {
    /// Whether something happens without the user doing anything.
    pub fn is_active(&self) -> bool {
        self.is_running() || *self == Self::Waiting
    }

    fn is_running(&self) -> bool {
        matches!(
            self,
            Self::Sending | Self::Reconnecting | Self::Comparing | Self::Finishing
        )
    }
}

#[derive(Clone)]
pub struct Upload {
    pub key: u32,
    pub name: String,
    pub size: i64,
    pub phase: ArcRwSignal<Phase>,
    /// Bytes that the server has confirmed.
    pub received: ArcRwSignal<i64>,
    details: SendWrapper<Rc<RefCell<Details>>>,
}

struct Details {
    file: Option<File>,
    folder: Option<i64>,
    on_conflict: NameConflict,
    /// Known once the server has agreed to the upload.
    id: Option<Uuid>,
    /// The file was chosen again and may be a different one.
    is_unverified: bool,
    task: Option<AbortHandle>,
}

/// All uploads of the signed-in user in this tab. They stop when the user signs out.
#[derive(Clone, Copy)]
pub struct Uploads {
    api: Api,
    toasts: Toasts,
    list: RwSignal<Vec<Upload>>,
    next_key: StoredValue<u32>,
    owner: StoredValue<Owner>,
    /// Told about every file that has been stored.
    on_stored: Callback<()>,
}

impl Uploads {
    /// Has to be called by the component that they belong to.
    pub fn new(api: Api, toasts: Toasts, on_stored: Callback<()>) -> Self {
        let this = Self {
            api,
            toasts,
            list: RwSignal::new(Vec::new()),
            next_key: StoredValue::new(0),
            owner: StoredValue::new(Owner::current().expect("called by a component")),
            on_stored,
        };
        let warning = window_event_listener(ev::beforeunload, move |event| {
            let is_active = |upload: &Upload| upload.phase.get_untracked().is_active();
            if api.session.is_signed_in_now()
                && this.list.with_untracked(|list| list.iter().any(is_active))
            {
                // Has the browser ask whether the user really wants to leave.
                event.prevent_default();
            }
        });
        on_cleanup(move || warning.remove());
        this
    }

    pub fn list(self) -> Vec<Upload> {
        self.list.get()
    }

    pub fn is_empty(self) -> bool {
        self.list.with(Vec::is_empty)
    }

    /// Adds uploads that were not finished in an earlier visit.
    pub async fn load_unfinished(self) {
        let unfinished = match self.api.uploads().await {
            Ok(unfinished) => unfinished,
            Err(error) => {
                self.toasts.error(format!(
                    "Unfinished uploads could not be loaded. {}",
                    error.message
                ));
                return;
            }
        };
        let known: HashSet<Uuid> = self.list.with_untracked(|list| {
            list.iter()
                .filter_map(|upload| upload.details.borrow().id)
                .collect()
        });
        for status in unfinished
            .into_iter()
            .filter(|status| !known.contains(&status.upload_id))
        {
            let details = Details {
                file: None,
                folder: status.parent_id,
                on_conflict: NameConflict::Fail,
                id: Some(status.upload_id),
                is_unverified: true,
                task: None,
            };
            self.push(
                status.filename,
                status.size_bytes,
                status.received_bytes,
                Phase::NeedsFile,
                details,
            );
        }
    }

    /// Starts uploading files into a folder, as soon as it is their turn.
    pub fn add(self, files: Vec<File>, folder: Option<i64>) {
        for file in files {
            let details = Details {
                file: Some(file.clone()),
                folder,
                on_conflict: NameConflict::Fail,
                id: None,
                is_unverified: false,
                task: None,
            };
            self.push(file.name(), file.size() as i64, 0, Phase::Waiting, details);
        }
        self.start_waiting();
    }

    fn push(self, name: String, size: i64, received: i64, phase: Phase, details: Details) {
        let key = self.next_key.get_value();
        self.next_key.set_value(key + 1);
        let upload = Upload {
            key,
            name,
            size,
            phase: ArcRwSignal::new(phase),
            received: ArcRwSignal::new(received),
            details: SendWrapper::new(Rc::new(RefCell::new(details))),
        };
        self.list.update(|list| list.push(upload));
    }

    fn start_waiting(self) {
        let list = self.list.get_untracked();
        let running = list
            .iter()
            .filter(|upload| upload.phase.get_untracked().is_running())
            .count();
        let waiting = list
            .into_iter()
            .filter(|upload| upload.phase.get_untracked() == Phase::Waiting);
        for upload in waiting.take(PARALLEL_UPLOADS.saturating_sub(running)) {
            self.start(upload);
        }
    }

    fn start(self, upload: Upload) {
        let (handle, registration) = AbortHandle::new_pair();
        upload.details.borrow_mut().task = Some(handle);
        upload.phase.set(Phase::Sending);
        let work = async move {
            let result = self.transfer(&upload).await;
            self.settle(&upload, result);
            self.start_waiting();
        };
        // Also ends together with the component that the uploads belong to.
        self.owner.with_value(|owner| {
            owner.with(|| {
                spawn_local_scoped_with_cancellation(async move {
                    let _ = Abortable::new(work, registration).await;
                });
            });
        });
    }

    fn settle(self, upload: &Upload, result: ApiResult<FileEntry>) {
        upload.details.borrow_mut().task = None;
        match result {
            Ok(_) => {
                upload.details.borrow_mut().file = None;
                upload.received.set(upload.size);
                upload.phase.set(Phase::Stored);
                self.on_stored.run(());
            }
            Err(error) if error.is(OTHER_CONTENT) => {
                let mut details = upload.details.borrow_mut();
                details.file = None;
                details.is_unverified = true;
                self.toasts.error(error.message);
                upload.phase.set(Phase::NeedsFile);
            }
            Err(error) => upload.phase.set(match error.code.as_str() {
                error_code::NAME_CONFLICT => Phase::NameTaken,
                error_code::PARENT_NOT_FOUND => Phase::FolderGone,
                _ => Phase::Failed(error.message),
            }),
        }
    }

    // What the user can do ---------------------------------------------------------------

    pub fn pause(self, upload: &Upload) {
        stop(upload);
        upload.phase.set(Phase::Paused);
        self.start_waiting();
    }

    pub fn resume(self, upload: &Upload) {
        upload.phase.set(Phase::Waiting);
        self.start_waiting();
    }

    pub fn keep_both(self, upload: &Upload) {
        upload.details.borrow_mut().on_conflict = NameConflict::Rename;
        self.resume(upload);
    }

    pub fn save_at_top_level(self, upload: &Upload) {
        upload.details.borrow_mut().folder = None;
        self.resume(upload);
    }

    /// Continues an upload of an earlier visit with a file that the user chose for it.
    pub fn continue_with(self, upload: &Upload, file: File) {
        if file.size() as i64 != upload.size || file.name() != upload.name {
            self.toasts.error(format!(
                "\"{}\" is a different file. Choose \"{}\" with a size of {}.",
                file.name(),
                upload.name,
                format::size(upload.size)
            ));
            return;
        }
        upload.details.borrow_mut().file = Some(file);
        self.resume(upload);
    }

    /// Gives an upload up and has the server delete what it has received.
    pub fn cancel(self, upload: &Upload) {
        stop(upload);
        let (key, name, phase) = (upload.key, upload.name.clone(), upload.phase.clone());
        let Some(id) = upload.details.borrow().id else {
            self.remove(key);
            self.start_waiting();
            return;
        };
        phase.set(Phase::Paused);
        spawn_local(async move {
            match self.api.cancel_upload(id).await {
                Err(error) if error.is(error_code::UPLOAD_ALREADY_COMPLETED) => {
                    phase.set(Phase::Stored);
                    self.toasts.error(format!(
                        "\"{name}\" has already been stored. You can delete it from the folder."
                    ));
                    self.on_stored.run(());
                }
                Err(error) if !error.is(error_code::UPLOAD_NOT_FOUND) => {
                    phase.set(Phase::Failed(format!(
                        "The upload could not be cancelled. {}",
                        error.message
                    )));
                }
                _ => {
                    self.remove(key);
                    // Its reserved space is free again.
                    self.on_stored.run(());
                }
            }
            self.start_waiting();
        });
    }

    pub fn clear_stored(self) {
        self.list
            .update(|list| list.retain(|upload| upload.phase.get_untracked() != Phase::Stored));
    }

    fn remove(self, key: u32) {
        self.list
            .update(|list| list.retain(|upload| upload.key != key));
    }

    // Transfer ---------------------------------------------------------------------------

    /// Everything from asking the server to its confirmation that the file is stored.
    /// Picks up whatever has been done before.
    async fn transfer(self, upload: &Upload) -> ApiResult<FileEntry> {
        let file = upload.details.borrow().file.clone();
        let file =
            file.ok_or_else(|| ApiError::new(LOCAL, "Choose the file again to continue."))?;
        // More than one round only if parts got lost or damaged on the server.
        for _ in 0..3 {
            let plan = self.plan(upload, &file).await?;
            for number in plan.missing {
                self.send_chunk(upload, &file, plan.id, plan.chunk_size, number)
                    .await?;
            }
            upload.phase.set(Phase::Finishing);
            let request = {
                let details = upload.details.borrow();
                UploadCompleteRequest {
                    on_conflict: Some(details.on_conflict),
                    parent_id: Some(details.folder),
                }
            };
            match self
                .persistently(upload, || self.api.complete_upload(plan.id, &request))
                .await
            {
                Err(error)
                    if error.is(error_code::UPLOAD_INCOMPLETE)
                        || error.is(error_code::CHUNK_DAMAGED) =>
                {
                    upload.phase.set(Phase::Sending);
                }
                result => return result,
            }
        }
        Err(ApiError::new(
            LOCAL,
            "The server repeatedly lost parts of this file. Its disk may be failing.",
        ))
    }

    /// Finds out what is still to be sent, registering the upload if it is new.
    async fn plan(self, upload: &Upload, file: &File) -> ApiResult<Plan> {
        let id = upload.details.borrow().id;
        if let Some(id) = id {
            match self
                .persistently(upload, || self.api.upload_status(id))
                .await
            {
                Ok(status) => return self.continue_plan(upload, file, status).await,
                // Expired, or discarded in another tab. Then it starts from the beginning.
                Err(error) if error.is(error_code::UPLOAD_NOT_FOUND) => {
                    upload.details.borrow_mut().id = None;
                    upload.received.set(0);
                }
                Err(error) => return Err(error),
            }
        }
        let request = {
            let details = upload.details.borrow();
            UploadInitiateRequest {
                filename: upload.name.clone(),
                size_bytes: upload.size,
                mime_type: Some(file.type_()).filter(|mime_type| !mime_type.is_empty()),
                parent_id: details.folder,
                on_conflict: details.on_conflict,
            }
        };
        request.validate()?;
        let answer = self
            .persistently(upload, || self.api.initiate_upload(&request))
            .await?;
        let mut details = upload.details.borrow_mut();
        details.id = Some(answer.upload_id);
        details.is_unverified = false;
        Ok(Plan {
            id: answer.upload_id,
            chunk_size: answer.chunk_size_bytes,
            missing: (1..=answer.total_chunks).collect(),
        })
    }

    async fn continue_plan(
        self,
        upload: &Upload,
        file: &File,
        status: UploadStatusResponse,
    ) -> ApiResult<Plan> {
        let mut plan = Plan {
            id: status.upload_id,
            chunk_size: status.chunk_size_bytes,
            missing: Vec::new(),
        };
        if status.status == UploadState::Completed {
            // Only the answer got lost. Asking again gives it.
            return Ok(plan);
        }
        let mut received: HashMap<i64, String> = status
            .received_chunks
            .into_iter()
            .map(|chunk| (chunk.chunk_number, chunk.sha256))
            .collect();
        if upload.details.borrow().is_unverified {
            upload.phase.set(Phase::Comparing);
            for number in 1..=status.total_chunks {
                let Some(expected) = received.get(&number) else {
                    continue;
                };
                let content = chunk_of(file, upload.size, plan.chunk_size, number)?;
                match device::sha256(&content).await {
                    Some(actual) if actual == *expected => {}
                    Some(_) => return Err(other_content(upload)),
                    // This browser cannot compare. Then everything is sent again, and
                    // the server refuses whatever differs from what it has.
                    None => {
                        received.clear();
                        break;
                    }
                }
            }
            upload.details.borrow_mut().is_unverified = false;
            upload.phase.set(Phase::Sending);
        }
        upload.received.set(status.received_bytes);
        plan.missing = (1..=status.total_chunks)
            .filter(|number| !received.contains_key(number))
            .collect();
        Ok(plan)
    }

    async fn send_chunk(
        self,
        upload: &Upload,
        file: &File,
        id: Uuid,
        chunk_size: i64,
        number: i64,
    ) -> ApiResult {
        let content = chunk_of(file, upload.size, chunk_size, number)?;
        let result = self
            .persistently(upload, || async {
                match self.api.upload_chunk(id, number, &content).await {
                    // Browsers report an unreadable file like a lost connection.
                    Err(error) if error.is(UNREACHABLE) && !device::is_readable(&content).await => {
                        Err(ApiError::new(LOCAL, UNREADABLE))
                    }
                    result => result,
                }
            })
            .await;
        match result {
            Ok(receipt) => {
                upload.received.set(receipt.received_bytes);
                Ok(())
            }
            Err(error) if error.is(error_code::CHUNK_CONFLICT) => Err(other_content(upload)),
            Err(error) => Err(error),
        }
    }

    /// Repeats a request while the server cannot be reached or is busy.
    async fn persistently<T, Fut>(self, upload: &Upload, request: impl Fn() -> Fut) -> ApiResult<T>
    where
        Fut: Future<Output = ApiResult<T>>,
    {
        let phase = upload.phase.get_untracked();
        for delay in RETRY_DELAYS {
            match request().await {
                Err(error) if error.is_temporary() => {
                    if !error.is(error_code::UPLOAD_BUSY) {
                        upload.phase.set(Phase::Reconnecting);
                    }
                    let delay = delay.max(error.retry_after_seconds.unwrap_or(0).min(60));
                    sleep(Duration::from_secs(delay.into())).await;
                }
                result => {
                    upload.phase.set(phase);
                    return result;
                }
            }
        }
        request().await
    }
}

struct Plan {
    id: Uuid,
    chunk_size: i64,
    missing: Vec<i64>,
}

const UNREADABLE: &str = "The file cannot be read any more. It was probably changed, moved or \
                          deleted. Cancel this upload and add the file again.";

fn other_content(upload: &Upload) -> ApiError {
    let message = format!(
        "This \"{}\" is not the file that was uploaded before, or it has changed since. \
         Choose the original, or cancel the upload and add the file again.",
        upload.name
    );
    ApiError::new(OTHER_CONTENT, &message)
}

fn stop(upload: &Upload) {
    if let Some(task) = upload.details.borrow_mut().task.take() {
        task.abort();
    }
}

/// A part of the file. Nothing is read yet: the browser does that while sending it.
fn chunk_of(file: &File, size: i64, chunk_size: i64, number: i64) -> ApiResult<Blob> {
    let (start, end) = chunk_range(size, chunk_size, number).ok_or_else(|| {
        ApiError::new(
            LOCAL,
            "The server asked for a part that this file does not have.",
        )
    })?;
    file.slice_with_f64_and_f64(start as f64, end as f64)
        .map_err(|_| ApiError::new(LOCAL, UNREADABLE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases() {
        for active in [
            Phase::Waiting,
            Phase::Sending,
            Phase::Reconnecting,
            Phase::Comparing,
            Phase::Finishing,
        ] {
            assert!(active.is_active(), "{active:?}");
        }
        assert!(!Phase::Waiting.is_running());
        for idle in [
            Phase::Paused,
            Phase::NeedsFile,
            Phase::NameTaken,
            Phase::FolderGone,
            Phase::Stored,
        ] {
            assert!(!idle.is_active(), "{idle:?}");
        }
        assert!(!Phase::Failed("x".into()).is_active());
    }
}
