use std::{
    collections::BTreeMap,
    fmt::Debug,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    str::FromStr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use reqwest::{
    cookie::{CookieStore, Jar},
    header::HeaderMap,
    Method,
};
use rustix::process::{kill_process, Pid, Signal};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use shared::{
    paths::{self, API_BASE, CSRF_HEADER},
    AuthResponse, ErrorResponse, FileEntry, FolderListing, SessionInfo, StorageQuota,
    UploadInitiateResponse,
};
use sqlx::{
    postgres::{PgConnectOptions, PgPoolOptions},
    ConnectOptions, Connection, PgPool,
};

pub const PASSWORD: &str = "Correct-Horse-9-Battery";
pub const JWT_SECRET: &str = "a-secret-that-is-only-used-in-these-tests";
/// Chunk size of the servers in these tests.
pub const CHUNK: usize = 1024 * 1024;

/// Bytes without any repetition that could hide mixed-up chunks.
pub fn sample(size: usize, seed: u64) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut bytes = Vec::with_capacity(size + 8);
    while bytes.len() < size {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.extend_from_slice(&state.to_le_bytes());
    }
    bytes.truncate(size);
    bytes
}

pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// An installation: its settings, database and storage directory, and the server process
/// while it is running. Everything is removed at the end of the test.
pub struct Site {
    pub pool: PgPool,
    settings: BTreeMap<String, String>,
    directory: tempfile::TempDir,
    admin: PgConnectOptions,
    database: String,
    process: Option<Child>,
    address: Arc<Mutex<String>>,
    log: Arc<Mutex<String>>,
}

impl Site {
    /// With an empty database and directory, and without a running server.
    pub async fn prepared(settings: &[(&str, &str)]) -> Self {
        let url = std::env::var("AR3MIS_TEST_DATABASE_URL").expect(
            "set AR3MIS_TEST_DATABASE_URL to a disposable PostgreSQL server, or use scripts/test.sh",
        );
        let admin = PgConnectOptions::from_str(&url)
            .expect("AR3MIS_TEST_DATABASE_URL is not valid")
            .log_statements(tracing::log::LevelFilter::Off);
        let database = format!("ar3mis_test_{}", uuid::Uuid::new_v4().simple());
        let mut connection = admin
            .connect()
            .await
            .expect("cannot reach the test database");
        let live: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM pg_database WHERE datname = 'ar3mis_cloud')",
        )
        .fetch_one(&mut connection)
        .await
        .unwrap();
        assert!(
            !live,
            "this server has a database ar3mis_cloud, which may be a real one"
        );
        sqlx::query(&format!("CREATE DATABASE {database}"))
            .execute(&mut connection)
            .await
            .unwrap();
        connection.close().await.unwrap();

        let directory = tempfile::tempdir().unwrap();
        let files = directory.path().join("files");
        std::fs::create_dir(&files).unwrap();
        let options = admin.clone().database(&database);
        let mut site = Self {
            pool: PgPoolOptions::new()
                .max_connections(3)
                .connect_lazy_with(options.clone()),
            settings: BTreeMap::new(),
            directory,
            admin,
            process: None,
            address: Arc::default(),
            log: Arc::default(),
            database,
        };
        for (name, value) in [
            ("AR3MIS_DATABASE_URL", options.to_url_lossy().as_str()),
            ("AR3MIS_STORAGE_ROOT", files.to_str().unwrap()),
            ("AR3MIS_JWT_SECRET", JWT_SECRET),
            ("AR3MIS_PORT", "0"),
            ("AR3MIS_LOG_FORMAT", "json"),
            ("AR3MIS_UPLOAD_CHUNK_SIZE_MB", "1"),
            ("AR3MIS_STORAGE_MIN_FREE_MB", "0"),
            ("AR3MIS_REGISTRATION_ENABLED", "true"),
            ("AR3MIS_SESSION_COOKIE_SECURE", "false"),
            ("AR3MIS_AUTH_RATE_LIMIT_ATTEMPTS", "1000"),
        ] {
            site.set(name, value);
        }
        for (name, value) in settings {
            site.set(name, value);
        }
        site
    }

    pub async fn started(settings: &[(&str, &str)]) -> Self {
        let mut site = Self::prepared(settings).await;
        site.start();
        site
    }

    /// An empty value removes the setting. Takes effect with the next start.
    pub fn set(&mut self, name: &str, value: &str) {
        self.settings.insert(name.into(), value.into());
    }

    pub fn settings(&self) -> BTreeMap<String, String> {
        self.settings.clone()
    }

    fn command(&self, program: &str, arguments: &[&str]) -> Command {
        let mut command = Command::new(program);
        // Nothing from the environment of the test, which may belong to another installation.
        command.args(arguments).env_clear().envs(&self.settings);
        command
    }

    pub fn start(&mut self) {
        self.start_through(env!("CARGO_BIN_EXE_ar3mis-cloud"), &["serve"]);
    }

    /// The server cannot write files that are larger than this.
    pub fn start_with_file_size_limit(&mut self, bytes: usize) {
        let script = format!(
            "trap '' XFSZ; ulimit -f {}; exec '{}' serve",
            bytes / 512,
            env!("CARGO_BIN_EXE_ar3mis-cloud"),
        );
        self.start_through("/bin/sh", &["-c", &script]);
    }

    fn start_through(&mut self, program: &str, arguments: &[&str]) {
        assert!(self.process.is_none(), "the server is already running");
        let mut process = self
            .command(program, arguments)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(process.stdout.take().unwrap());
        let errors = BufReader::new(process.stderr.take().unwrap());
        self.process = Some(process);
        let log = self.log.clone();
        std::thread::spawn({
            let log = log.clone();
            move || {
                for line in errors.lines().map_while(Result::ok) {
                    log.lock().unwrap().push_str(&format!("{line}\n"));
                }
            }
        });
        let (found, address) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if line.contains("Ar3mis Cloud API is running") {
                    let line: Value = serde_json::from_str(&line).unwrap();
                    let _ = found.send(line["address"].as_str().unwrap().to_string());
                }
                let mut log = log.lock().unwrap();
                log.push_str(&line);
                log.push('\n');
            }
        });
        match address.recv_timeout(Duration::from_secs(30)) {
            Ok(address) => *self.address.lock().unwrap() = address,
            // The log follows when the site is dropped.
            Err(_) => panic!("the server did not start"),
        }
    }

    /// The way Docker and systemd stop it.
    pub fn stop(&mut self) {
        let mut process = self.process.take().expect("the server is not running");
        kill_process(Pid::from_child(&process), Signal::TERM).unwrap();
        assert!(process.wait().unwrap().success(), "{}", self.log());
    }

    /// Like a power cut: the process gets no chance to finish anything.
    pub fn crash(&mut self) {
        let mut process = self.process.take().expect("the server is not running");
        process.kill().unwrap();
        process.wait().unwrap();
    }

    pub fn restart(&mut self) {
        self.stop();
        self.start();
    }

    /// Runs an administrative command to its end. Answers with whether it succeeded, and
    /// with what it printed.
    pub fn run(&self, arguments: &[&str]) -> (bool, String) {
        self.run_with_input(arguments, "")
    }

    pub fn run_with_input(&self, arguments: &[&str], input: &str) -> (bool, String) {
        let mut process = self
            .command(env!("CARGO_BIN_EXE_ar3mis-cloud"), arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Dropped right away, which ends the input. A command that does not read it may be gone.
        let _ = process.stdin.take().unwrap().write_all(input.as_bytes());
        let output = process.wait_with_output().unwrap();
        let text = [output.stdout, output.stderr].concat();
        (output.status.success(), String::from_utf8(text).unwrap())
    }

    /// Everything the server has logged so far.
    pub fn log(&self) -> String {
        self.log.lock().unwrap().clone()
    }

    pub fn memory_peak_bytes(&self) -> u64 {
        let id = self.process.as_ref().unwrap().id();
        let status = std::fs::read_to_string(format!("/proc/{id}/status")).unwrap();
        let line = status
            .lines()
            .find(|line| line.starts_with("VmHWM:"))
            .unwrap();
        line.split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u64>()
            .unwrap()
            * 1024
    }

    pub fn files(&self) -> PathBuf {
        self.directory.path().join("files")
    }

    /// Paths of all files below the storage directory, relative to it, except the marker.
    pub fn stored_paths(&self) -> Vec<String> {
        fn visit(directory: &std::path::Path, found: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    visit(&path, found);
                } else {
                    found.push(path);
                }
            }
        }
        let mut found = Vec::new();
        visit(&self.files(), &mut found);
        let mut paths: Vec<String> = found
            .iter()
            .map(|path| {
                path.strip_prefix(self.files())
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_string()
            })
            .filter(|path| path != ".ar3mis-storage")
            .collect();
        paths.sort();
        paths
    }

    pub async fn sql(&self, statements: &str) {
        sqlx::raw_sql(statements)
            .execute(&self.pool)
            .await
            .unwrap_or_else(|error| panic!("{error}\n{statements}"));
    }

    pub async fn value<T>(&self, query: &str) -> T
    where
        T: for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send + Unpin,
    {
        sqlx::query_scalar(query)
            .fetch_one(&self.pool)
            .await
            .unwrap_or_else(|error| panic!("{error}\n{query}"))
    }

    /// A browser that has never been here.
    pub fn visitor(&self) -> Client {
        let jar = Arc::new(Jar::default());
        Client {
            http: reqwest::Client::builder()
                .cookie_provider(jar.clone())
                .no_proxy()
                .user_agent("Mozilla/5.0 (X11; Linux x86_64) Gecko/20100101 Firefox/140.0")
                .build()
                .unwrap(),
            jar,
            address: self.address.clone(),
            csrf: Mutex::default(),
        }
    }

    /// A browser that is signed in to a new account `<name>@example.com`.
    pub async fn register(&self, name: &str) -> Client {
        let client = self.visitor();
        let body = json!({"username": name, "email": email(name), "password": PASSWORD});
        let session: AuthResponse = client.post(paths::AUTH_REGISTER, body).await.ok();
        client.use_csrf(&session.csrf_token);
        client
    }

    /// Another browser of an existing account.
    pub async fn sign_in(&self, name: &str) -> Client {
        let client = self.visitor();
        client.sign_in(name, PASSWORD).await.ok::<AuthResponse>();
        client
    }
}

pub fn email(name: &str) -> String {
    format!("{name}@example.com")
}

impl Drop for Site {
    fn drop(&mut self) {
        if let Some(mut process) = self.process.take() {
            let _ = process.kill();
            let _ = process.wait();
        }
        if std::thread::panicking() {
            eprintln!("--- log of the server ---\n{}", self.log());
        }
        // The runtime of the test cannot be used here.
        let (admin, database) = (self.admin.clone(), self.database.clone());
        let _ = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let mut connection = admin.connect().await?;
                sqlx::query(&format!("DROP DATABASE {database} WITH (FORCE)"))
                    .execute(&mut connection)
                    .await?;
                connection.close().await
            })
        })
        .join();
    }
}

/// Talks to the API like the browser app does.
pub struct Client {
    http: reqwest::Client,
    jar: Arc<Jar>,
    address: Arc<Mutex<String>>,
    csrf: Mutex<Option<String>>,
}

impl Client {
    pub fn url(&self, path: &str) -> String {
        format!("http://{}{API_BASE}{path}", self.address.lock().unwrap())
    }

    pub fn address(&self) -> String {
        self.address.lock().unwrap().clone()
    }

    pub fn use_csrf(&self, token: &str) {
        *self.csrf.lock().unwrap() = Some(token.into());
    }

    pub fn csrf(&self) -> String {
        self.csrf.lock().unwrap().clone().unwrap_or_default()
    }

    /// The cookies as a browser would send them to this path.
    pub fn cookies(&self, path: &str) -> String {
        self.jar
            .cookies(&self.url(path).parse().unwrap())
            .map(|cookies| cookies.to_str().unwrap().to_string())
            .unwrap_or_default()
    }

    /// Replaces one cookie, or removes it with an empty value.
    pub fn set_cookie(&self, name: &str, value: &str, path: &str) {
        let expires = if value.is_empty() { "; Max-Age=0" } else { "" };
        self.jar.add_cookie_str(
            &format!("{name}={value}; Path={path}{expires}"),
            &self.url("").parse().unwrap(),
        );
    }

    /// With the CSRF token of the session, if there is one.
    pub fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let request = self.http.request(method, self.url(path));
        match &*self.csrf.lock().unwrap() {
            Some(token) => request.header(CSRF_HEADER, token),
            None => request,
        }
    }

    pub async fn send(&self, method: Method, path: &str, body: Option<Value>) -> Reply {
        let mut request = self.request(method, path);
        if let Some(body) = body {
            request = request.json(&body);
        }
        Reply::to(request).await
    }

    pub async fn get(&self, path: &str) -> Reply {
        self.send(Method::GET, path, None).await
    }

    pub async fn post(&self, path: &str, body: Value) -> Reply {
        self.send(Method::POST, path, Some(body)).await
    }

    pub async fn patch(&self, path: &str, body: Value) -> Reply {
        self.send(Method::PATCH, path, Some(body)).await
    }

    pub async fn delete(&self, path: &str) -> Reply {
        self.send(Method::DELETE, path, None).await
    }

    pub async fn sign_in(&self, name: &str, password: &str) -> Reply {
        let body = json!({"email": email(name), "password": password});
        let reply = self.post(paths::AUTH_LOGIN, body).await;
        if reply.status == 200 {
            let session: AuthResponse = serde_json::from_slice(&reply.body).unwrap();
            self.use_csrf(&session.csrf_token);
        }
        reply
    }

    pub async fn session(&self) -> SessionInfo {
        self.get(paths::AUTH_SESSION).await.ok()
    }

    pub async fn quota(&self) -> StorageQuota {
        self.get(paths::FILES_QUOTA).await.ok()
    }

    pub async fn folder(&self, name: &str, parent_id: Option<i64>) -> FileEntry {
        let body = json!({"name": name, "parent_id": parent_id});
        self.post(paths::FILES_FOLDER, body).await.ok()
    }

    pub async fn list(&self, parent_id: Option<i64>) -> FolderListing {
        self.get(&paths::list_files(parent_id, 1, 200, false))
            .await
            .ok()
    }

    /// Names in a folder, in the order in which they are shown.
    pub async fn names(&self, parent_id: Option<i64>) -> Vec<String> {
        let listing = self.list(parent_id).await;
        listing
            .page
            .items
            .into_iter()
            .map(|item| item.name)
            .collect()
    }

    pub async fn initiate(
        &self,
        name: &str,
        parent_id: Option<i64>,
        size: usize,
    ) -> UploadInitiateResponse {
        self.try_initiate(name, parent_id, size as i64).await.ok()
    }

    pub async fn try_initiate(&self, name: &str, parent_id: Option<i64>, size: i64) -> Reply {
        let body = json!({"filename": name, "parent_id": parent_id, "size_bytes": size});
        self.post(paths::UPLOADS_INITIATE, body).await
    }

    pub async fn chunk(&self, upload_id: uuid::Uuid, number: i64, bytes: &[u8]) -> Reply {
        let path = paths::upload_chunk(upload_id, number);
        Reply::to(self.request(Method::POST, &path).body(bytes.to_vec())).await
    }

    pub async fn complete(&self, upload_id: uuid::Uuid) -> Reply {
        self.send(Method::POST, &paths::upload_complete(upload_id), None)
            .await
    }

    /// The whole way of a file from the browser to the server.
    pub async fn upload(&self, name: &str, parent_id: Option<i64>, bytes: &[u8]) -> FileEntry {
        let upload = self.initiate(name, parent_id, bytes.len()).await;
        for (index, chunk) in bytes.chunks(upload.chunk_size_bytes as usize).enumerate() {
            self.chunk(upload.upload_id, index as i64 + 1, chunk)
                .await
                .done();
        }
        self.complete(upload.upload_id).await.ok()
    }

    pub async fn download(&self, file_id: i64) -> Reply {
        self.get(&paths::file_download(file_id)).await
    }
}

pub struct Reply {
    request: String,
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Reply {
    pub async fn to(request: reqwest::RequestBuilder) -> Self {
        let (http, request) = request.build_split();
        let request = request.unwrap();
        let description = format!("{} {}", request.method(), request.url());
        let response = http
            .execute(request)
            .await
            .unwrap_or_else(|error| panic!("{description}: {error:?}"));
        Self {
            request: description,
            status: response.status().as_u16(),
            headers: response.headers().clone(),
            body: response.bytes().await.unwrap().to_vec(),
        }
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .map_or("", |value| value.to_str().unwrap())
    }

    /// Has to be a success.
    #[track_caller]
    pub fn done(self) -> Self {
        assert!(
            (200..300).contains(&self.status),
            "{}: {} {}",
            self.request,
            self.status,
            self.text()
        );
        self
    }

    #[track_caller]
    pub fn ok<T: DeserializeOwned + Debug>(self) -> T {
        let reply = self.done();
        serde_json::from_slice(&reply.body)
            .unwrap_or_else(|error| panic!("{}: {error}: {}", reply.request, reply.text()))
    }

    /// Has to be refused with this status and this code.
    #[track_caller]
    pub fn fails(self, status: u16, code: &str) -> ErrorResponse {
        let error: ErrorResponse = serde_json::from_slice(&self.body)
            .unwrap_or_else(|_| panic!("{}: {} {}", self.request, self.status, self.text()));
        assert_eq!(
            (self.status, error.error.as_str()),
            (status, code),
            "{}: {}",
            self.request,
            error.message
        );
        error
    }
}

/// Waits for something that happens in the background.
pub async fn eventually(what: &str, mut happened: impl AsyncFnMut() -> bool) {
    let started = Instant::now();
    while !happened().await {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{what} did not happen"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
