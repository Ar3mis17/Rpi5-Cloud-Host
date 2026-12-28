//! What the owner of the server deals with: settings, health, the disk, administration.

use reqwest::Method;
use serde_json::{json, Value};
use shared::{paths, ErrorResponse, HealthResponse};
use tokio::{
    net::{TcpListener, TcpStream},
    task::{JoinHandle, JoinSet},
};

use crate::support::{email, Reply, Site, PASSWORD};

// Starting the server blocks a thread, while the relay to the database has to go on.
#[tokio::test(flavor = "multi_thread")]
async fn health_says_what_is_wrong_with_the_right_status() {
    let mut site = Site::started(&[]).await;
    let visitor = site.visitor();
    let short = format!("http://{}/health", visitor.address());
    for url in [short.clone(), visitor.url(paths::HEALTH)] {
        let reply = Reply::to(reqwest::Client::new().get(url)).await;
        assert_eq!(reply.status, 200);
        let health: HealthResponse = reply.ok();
        assert_eq!(
            (
                health.status.as_str(),
                health.database.as_str(),
                health.storage.as_str()
            ),
            ("healthy", "connected", "writable")
        );
    }
    let port = visitor.address().rsplit(':').next().unwrap().to_string();
    site.set("AR3MIS_PORT", &port);
    assert!(site.run(&["healthcheck"]).0);

    // The disk disappears while the server is running. (The result is reused for a while,
    // so this needs a new process.)
    site.restart();
    let ada = site.register("ada").await;
    let upload = ada.initiate("a.txt", None, 1).await;
    let root = site.files();
    let elsewhere = root.with_file_name("unmounted");
    std::fs::rename(&root, &elsewhere).unwrap();
    let unhealthy = |reply: Reply| -> HealthResponse {
        assert_eq!(reply.status, 503, "{}", reply.text());
        serde_json::from_slice(&reply.body).unwrap()
    };
    let health = unhealthy(visitor.get(paths::HEALTH).await);
    assert_eq!(
        (health.database.as_str(), health.storage.as_str()),
        ("connected", "unavailable")
    );
    let (success, output) = site.run(&["healthcheck"]);
    assert!(!success && output.contains("unhealthy"), "{output}");
    // Nothing is created where the disk is missing, neither now nor after a restart.
    ada.chunk(upload.upload_id, 1, b"x")
        .await
        .fails(500, "INTERNAL_ERROR");
    ada.try_initiate("b.txt", None, 1)
        .await
        .fails(500, "INTERNAL_ERROR");
    assert!(!root.exists());
    site.stop();
    let (success, output) = site.run(&["serve"]);
    assert!(
        !success && output.contains("Is the disk mounted?"),
        "{output}"
    );
    std::fs::rename(&elsewhere, &root).unwrap();
    site.start();

    // The database disappears.
    let mut database: url::Url = site.settings()["AR3MIS_DATABASE_URL"].parse().unwrap();
    let mut relay = Relay::to(&database).await;
    database.set_host(Some("127.0.0.1")).unwrap();
    database.set_port(Some(relay.port)).unwrap();
    site.set("AR3MIS_DATABASE_URL", database.as_str());
    site.restart();
    visitor.get(paths::HEALTH).await.done();
    relay.switch_off();
    let health = unhealthy(visitor.get(paths::HEALTH).await);
    assert_eq!(
        (health.status.as_str(), health.database.as_str()),
        ("unhealthy", "disconnected")
    );
    let reply = visitor.sign_in("ada", PASSWORD).await;
    assert_eq!(reply.header("retry-after"), "5");
    reply.fails(503, "SERVICE_UNAVAILABLE");
    relay.switch_on().await;
    crate::support::eventually("recovering", async || {
        visitor.get(paths::HEALTH).await.status == 200
    })
    .await;
}

#[tokio::test]
async fn wrong_settings_are_named_before_anything_happens() {
    let mut site = Site::prepared(&[]).await;
    for (name, value, expected) in [
        ("AR3MIS_JWT_SECRET", "", "AR3MIS_JWT_SECRET"),
        ("AR3MIS_JWT_SECRET", "too short", "32"),
        ("AR3MIS_PORT", "eighty", "AR3MIS_PORT"),
        ("AR3MIS_STORAGE_ROOT", "", "AR3MIS_STORAGE_ROOT"),
        (
            "AR3MIS_UPLOAD_CHUNK_SIZE_MB",
            "0",
            "AR3MIS_UPLOAD_CHUNK_SIZE_MB",
        ),
        (
            "AR3MIS_CORS_ALLOW_ORIGINS",
            "*",
            "AR3MIS_CORS_ALLOW_ORIGINS",
        ),
        (
            "AR3MIS_REGISTRATION_ENABLED",
            "maybe",
            "AR3MIS_REGISTRATION_ENABLED",
        ),
        ("AR3MIS_SMTP_HOST", "mail.example.com", "AR3MIS_SMTP_FROM"),
    ] {
        let mut settings = site.settings();
        site.set(name, value);
        let (success, output) = site.run(&["serve"]);
        assert!(
            !success && output.contains(expected),
            "{name}={value}: {output}"
        );
        assert!(
            !output.contains("ar3mis_test:"),
            "the database password is in: {output}"
        );
        // Everything is back to normal for the next one.
        site.set(name, &settings.remove(name).unwrap_or_default());
    }
    assert_eq!(
        site.value::<i64>("SELECT COUNT(*) FROM pg_tables WHERE schemaname = 'public'")
            .await,
        0
    );

    // A typing error would otherwise go unnoticed.
    site.set("AR3MIS_UPLOAD_MAX_SIZE", "5");
    site.start();
    assert!(site
        .log()
        .contains("AR3MIS_UPLOAD_MAX_SIZE is set, but there is no such setting"));
}

#[tokio::test]
async fn another_disk_is_not_accepted() {
    let mut site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let file = ada.upload("a.txt", None, b"content").await;
    site.stop();
    let marker = site.files().join(".ar3mis-storage");
    let id = std::fs::read_to_string(&marker).unwrap();

    // An empty directory where the disk should be mounted.
    std::fs::remove_file(&marker).unwrap();
    let (success, output) = site.run(&["serve"]);
    assert!(!success && output.contains("not mounted"), "{output}");
    std::fs::write(&marker, "00000000-0000-0000-0000-000000000000\n").unwrap();
    let (success, output) = site.run(&["serve"]);
    assert!(
        !success && output.contains("a different database"),
        "{output}"
    );

    // After restoring a backup, the owner confirms that the two belong together.
    let (success, output) = site.run(&["adopt-storage"]);
    assert!(
        success && output.contains("1 of 1 files are there"),
        "{output}"
    );
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), id);
    site.start();
    assert_eq!(ada.download(file.id).await.done().body, b"content");

    site.stop();
    std::fs::remove_dir_all(site.files().join("users")).unwrap();
    std::fs::remove_file(&marker).unwrap();
    let (success, output) = site.run(&["adopt-storage"]);
    assert!(
        !success && output.contains("not the right directory"),
        "{output}"
    );
    assert!(!marker.exists());
}

#[tokio::test]
async fn administration_on_the_command_line() {
    let mut site = Site::prepared(&[("AR3MIS_REGISTRATION_ENABLED", "false")]).await;
    let create = |name: &str, password: &str| {
        let arguments = [
            "create-user",
            "--username",
            name,
            "--email",
            &email(name),
            "--quota-gb",
            "2",
        ]
        .map(str::to_string);
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        site.run_with_input(&arguments, &format!("{password}\n"))
    };
    // This also sets up the database of a new installation.
    let (success, output) = create("ada", PASSWORD);
    assert!(success && output.contains("ada@example.com"), "{output}");
    assert!(!output.contains(PASSWORD));
    let (success, output) = create("ada", PASSWORD);
    assert!(!success && output.contains("already"), "{output}");
    let (success, output) = create("grace", "short");
    assert!(!success && output.contains("at least 12"), "{output}");

    site.start();
    let ada = site.sign_in("ada").await;
    assert_eq!(ada.quota().await.quota_bytes, 2 << 30);
    let (success, _) = site.run(&["set-quota", "--email", "Ada@example.com", "--quota-gb", "5"]);
    assert!(success);
    assert_eq!(ada.quota().await.quota_bytes, 5 << 30);
    let (success, output) = site.run(&[
        "set-quota",
        "--email",
        "nobody@example.com",
        "--quota-gb",
        "5",
    ]);
    assert!(!success && output.contains("no account"), "{output}");
    let (success, output) = site.run(&["reset-link", "--email", "ada@example.com"]);
    assert!(
        !success && output.contains("AR3MIS_PUBLIC_BASE_URL"),
        "{output}"
    );

    // While the server is running.
    let first = ada.upload("first.txt", None, b"first").await;
    ada.upload("second.txt", None, b"second").await;
    let (success, output) = site.run(&["storage-audit"]);
    assert!(success && output.contains("No damage found."), "{output}");
    let owner: i64 = site.value("SELECT id FROM users").await;
    let key: String = site
        .value(&format!(
            "SELECT storage_key FROM files WHERE id = {}",
            first.id
        ))
        .await;
    let directory = site.files().join(format!("users/{owner}/files"));
    std::fs::write(directory.join(&key), b"FIRST").unwrap();
    std::fs::write(directory.join("unknown"), b"?").unwrap();
    let (success, output) = site.run(&["storage-audit"]);
    assert!(success && output.contains("files/unknown"), "{output}");
    let (success, output) = site.run(&["storage-audit", "--verify-checksums"]);
    assert!(
        !success && output.contains("does not match its checksum"),
        "{output}"
    );
    std::fs::remove_file(directory.join(&key)).unwrap();
    let (success, output) = site.run(&["storage-audit"]);
    assert!(
        !success && output.contains("Missing on the disk: 1"),
        "{output}"
    );
    // It only looks.
    assert!(directory.join("unknown").exists());
}

#[tokio::test]
async fn addresses_that_do_not_exist_and_other_origins() {
    let mut site = Site::started(&[]).await;
    let visitor = site.visitor();
    for path in ["/nothing", "/files/1/nothing", "/api/v1/files"] {
        visitor.get(path).await.fails(404, "NOT_FOUND");
    }
    let outside =
        Reply::to(reqwest::Client::new().get(format!("http://{}/", visitor.address()))).await;
    outside.fails(404, "NOT_FOUND");
    let wrong_method = visitor.send(Method::PUT, paths::AUTH_LOGIN, None).await;
    assert_eq!(wrong_method.header("allow"), "POST");
    wrong_method.fails(405, "METHOD_NOT_ALLOWED");
    visitor.get(&format!("{}/", paths::HEALTH)).await.done();
    // Not JSON at all, and too much of it.
    let request = visitor
        .request(Method::POST, paths::AUTH_LOGIN)
        .header("content-type", "application/json");
    let error: ErrorResponse = Reply::to(request.body("{\"password\": \"hunter2"))
        .await
        .fails(400, "VALIDATION_ERROR");
    assert!(!error.message.contains("hunter2"));
    let huge = json!({"email": email("ada"), "password": "x".repeat(100_000)});
    let reply = visitor.post(paths::AUTH_LOGIN, huge).await;
    assert_eq!(reply.status, 413, "{}", reply.text());

    // Other websites get no permission from the browser unless they are configured.
    let preflight = |origin: &'static str| {
        let request = visitor
            .request(Method::OPTIONS, paths::FILES)
            .header("origin", origin)
            .header("access-control-request-method", "DELETE")
            .header("access-control-request-headers", "x-csrf-token");
        Reply::to(request)
    };
    assert_eq!(
        preflight("https://app.example.com")
            .await
            .header("access-control-allow-origin"),
        ""
    );
    site.set("AR3MIS_CORS_ALLOW_ORIGINS", "https://app.example.com");
    site.restart();
    let allowed = preflight("https://app.example.com").await;
    assert_eq!(
        allowed.header("access-control-allow-origin"),
        "https://app.example.com"
    );
    assert_eq!(allowed.header("access-control-allow-credentials"), "true");
    assert_eq!(
        preflight("https://evil.example.com")
            .await
            .header("access-control-allow-origin"),
        ""
    );
    let _: Value = visitor.get(paths::AUTH_SESSION).await.ok();
}

/// Stands between the server and PostgreSQL and can be switched off.
struct Relay {
    port: u16,
    database: String,
    task: JoinHandle<()>,
}

impl Relay {
    async fn to(database: &url::Url) -> Self {
        let database = format!(
            "{}:{}",
            database.host_str().unwrap(),
            database.port().unwrap_or(5432)
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(Self::run(listener, database.clone()));
        Self {
            port,
            database,
            task,
        }
    }

    async fn run(listener: TcpListener, database: String) {
        // Dropped with the task, which closes all of them.
        let mut connections = JoinSet::new();
        while let Ok((mut client, _)) = listener.accept().await {
            let mut server = TcpStream::connect(&database).await.unwrap();
            connections.spawn(async move {
                let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
            });
        }
    }

    fn switch_off(&mut self) {
        self.task.abort();
    }

    async fn switch_on(&mut self) {
        let listener = TcpListener::bind(("127.0.0.1", self.port)).await.unwrap();
        self.task = tokio::spawn(Self::run(listener, self.database.clone()));
    }
}
