//! Upgrading databases of earlier versions without losing anything.

use backend::db::MIGRATOR;
use serde_json::json;
use shared::{paths, FileEntry, PaginatedResponse, ReceivedShareResponse, TrashEntry};

use crate::support::{sha256, Site, PASSWORD};

const DUMP: &str = include_str!("fixtures/fastapi.sql");
/// Path below the storage directory and content of every file in the dump. The former
/// version stored finished files exactly like the current one.
const KNOWN_KEY: &str = "users/1/files/590f7f14-a138-492a-a196-4c2561799a1f";
const KNOWN_SHA256: &str = "7037a47034b9802bd40eb4dd014a42e95a0a4532b8e90942a6e7086764238dbb";
const SMALL_FILES: [(&str, &str); 3] = [
    (
        "users/1/files/0d9d3b6b-8dc3-400c-99e1-412835ebdd33",
        "first version\n",
    ),
    (
        "users/1/files/96a7f5ed-4d2a-4ae1-82c0-5ff08c7ffd52",
        "second version\n",
    ),
    (
        "users/2/files/2d250d86-4597-42a3-a79d-7bb21bf654a3",
        "grace stored this below a folder of ada\n",
    ),
];

fn known_content() -> Vec<u8> {
    (0..2_097_289usize)
        .map(|i| ((i * 7 + i / 251) % 256) as u8)
        .collect()
}

/// The database and the disk as the former version left them.
async fn fastapi_site() -> Site {
    let site = Site::prepared(&[]).await;
    site.sql(DUMP).await;
    for owner in ["users/1/files", "users/2/files", "users/1/temp/unfinished"] {
        std::fs::create_dir_all(site.files().join(owner)).unwrap();
    }
    std::fs::write(site.files().join(KNOWN_KEY), known_content()).unwrap();
    for (path, content) in SMALL_FILES {
        std::fs::write(site.files().join(path), content).unwrap();
    }
    std::fs::write(site.files().join("users/1/temp/unfinished/chunk_1"), "part").unwrap();
    site
}

/// Everything in the database, for noticing any change.
async fn contents(site: &Site) -> Vec<String> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT format('%I.%I', schemaname, tablename) FROM pg_tables
         WHERE schemaname NOT IN ('pg_catalog', 'information_schema') ORDER BY 1",
    )
    .fetch_all(&site.pool)
    .await
    .unwrap();
    let mut contents = Vec::new();
    for table in tables {
        let query = format!(
            "SELECT COALESCE(string_agg(t::text, E'\\n' ORDER BY t::text), '') FROM {table} t"
        );
        contents.push(format!("{table}\n{}", site.value::<String>(&query).await));
    }
    contents
}

#[tokio::test]
async fn a_fastapi_installation_keeps_its_accounts_files_and_shares() {
    let mut site = fastapi_site().await;
    assert_eq!(sha256(&known_content()), KNOWN_SHA256);
    let (before, paths_before) = (contents(&site).await, site.stored_paths());

    // The new version does not touch it unasked, and says what to do.
    let (success, output) = site.run(&["serve"]);
    assert!(!success && output.contains("upgrade-legacy"), "{output}");
    let (success, output) = site.run(&["migrate"]);
    assert!(
        !success && output.contains("Nothing was changed"),
        "{output}"
    );

    let (success, report) = site.run(&["upgrade-legacy", "--verify-checksums"]);
    assert!(success, "{report}");
    for expected in [
        "Accounts: 2. Folders: 1. Files: 4,",
        "Checked size and checksum of 4 files.",
        "No damage found.",
        "item 5: \"notes.txt\" is now \"notes (5).txt\"",
        "item 6: \"in ada's folder.txt\"",
        "share 2 of item 4: a public link",
        "share 3 of item 4: there is no permission \"write\" anymore",
        "share 4 of item 5: expired",
        "Nothing was changed",
    ] {
        assert!(
            report.contains(expected),
            "\"{expected}\" is missing in:\n{report}"
        );
    }
    assert_eq!(contents(&site).await, before);
    assert_eq!(site.stored_paths(), paths_before);

    let (success, report) = site.run(&["upgrade-legacy", "--apply", "--verify-checksums"]);
    assert!(
        success && report.contains("The database was converted."),
        "{report}"
    );
    assert_eq!(site.stored_paths(), paths_before);
    // The old tables are kept word for word.
    let kept: Vec<String> = contents(&site)
        .await
        .into_iter()
        .filter_map(|table| Some(table.strip_prefix("legacy_fastapi.")?.to_string()))
        .collect();
    let expected: Vec<String> = before
        .iter()
        .map(|table| table.strip_prefix("public.").unwrap().to_string())
        .collect();
    assert_eq!(kept, expected);

    site.start();
    // Same address and password as before.
    let ada = site.visitor();
    ada.sign_in("ada", PASSWORD).await.done();
    assert_eq!(
        ada.names(None).await,
        ["Reports", "notes (5).txt", "notes.txt"]
    );
    let reports = ada.list(Some(1)).await;
    let known = &reports.page.items[0];
    assert_eq!(
        (known.id, known.name.as_str(), known.size_bytes),
        (3, "known.bin", 2_097_289)
    );
    let download = ada.download(known.id).await.done();
    assert_eq!(sha256(&download.body), KNOWN_SHA256);
    assert_eq!(ada.download(4).await.done().body, b"first version\n");
    assert_eq!(ada.quota().await.used_bytes, 2_097_289 + 14 + 15);

    // Only what the owner had shared with this person for reading.
    let grace = site.visitor();
    grace.sign_in("grace", PASSWORD).await.done();
    let received: Vec<ReceivedShareResponse> = grace.get(paths::SHARES_RECEIVED).await.ok();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].file_name, "known.bin");
    let path = paths::share_download(&received[0].share_token);
    assert_eq!(sha256(&grace.get(&path).await.done().body), KNOWN_SHA256);
    site.visitor()
        .get(&path)
        .await
        .fails(401, "SHARE_LOGIN_REQUIRED");
    for id in [3, 4, 5] {
        grace.download(id).await.fails(404, "NOT_FOUND");
    }
    // This one was below a folder that is not hers.
    assert_eq!(grace.names(None).await, ["in ada's folder.txt"]);

    // And it goes on: new items get new IDs.
    let new = ada.upload("new.txt", Some(1), b"new").await;
    assert!(new.id > 6);
    ada.post(
        paths::SHARES,
        json!({"file_id": new.id, "access": "public"}),
    )
    .await
    .done();
    let (success, output) = site.run(&["storage-audit", "--verify-checksums"]);
    assert!(
        success && output.contains("Checked size and checksum of 5 files."),
        "{output}"
    );
    let (success, output) = site.run(&["upgrade-legacy", "--apply"]);
    assert!(
        success && output.contains("already has the current format"),
        "{output}"
    );
}

/// The former API created missing tables when it started. Where nobody ran Alembic before,
/// there is no `alembic_version`.
#[tokio::test]
async fn a_fastapi_database_without_alembic_is_converted_as_well() {
    let site = fastapi_site().await;
    site.sql("DROP TABLE alembic_version").await;
    let (success, output) = site.run(&["serve"]);
    assert!(!success && output.contains("upgrade-legacy"), "{output}");
    let (success, report) = site.run(&["upgrade-legacy", "--apply", "--verify-checksums"]);
    assert!(
        success
            && report.contains("Accounts: 2. Folders: 1. Files: 4,")
            && report.contains("The database was converted."),
        "{report}"
    );
}

/// Nobody could create an account with the last state of the former version.
#[tokio::test]
async fn an_empty_fastapi_database_becomes_like_a_new_one() {
    let mut site = Site::prepared(&[]).await;
    site.sql(DUMP).await;
    site.sql(
        "DROP TABLE alembic_version;
         TRUNCATE users, user_storage, files, shares, sessions, activity_logs RESTART IDENTITY",
    )
    .await;
    let (success, report) = site.run(&["upgrade-legacy", "--apply"]);
    assert!(
        success
            && report.contains("Accounts: 0. Folders: 0. Files: 0,")
            && report.contains("The database was converted."),
        "{report}"
    );
    let (success, output) = site.run_with_input(
        &[
            "create-user",
            "--username",
            "ada",
            "--email",
            "ada@example.com",
        ],
        &format!("{PASSWORD}\n"),
    );
    assert!(success, "{output}");
    site.start();
    let ada = site.visitor();
    ada.sign_in("ada", PASSWORD).await.done();
    let file = ada.upload("first.txt", None, b"first").await;
    assert_eq!(ada.download(file.id).await.done().body, b"first");
}

#[tokio::test]
async fn a_conversion_that_cannot_be_right_is_refused() {
    let mut site = fastapi_site().await;
    let before = contents(&site).await;

    // The disk is not mounted.
    let files = site.files().display().to_string();
    let other = site.files().with_file_name("other");
    std::fs::create_dir(&other).unwrap();
    site.set("AR3MIS_STORAGE_ROOT", other.to_str().unwrap());
    let (success, output) = site.run(&["upgrade-legacy", "--apply"]);
    assert!(
        !success && output.contains("none of the 4 files"),
        "{output}"
    );
    assert_eq!(std::fs::read_dir(&other).unwrap().count(), 0);
    site.set("AR3MIS_STORAGE_ROOT", &files);

    // Two people would share one address.
    site.sql("UPDATE users SET email = 'ADA@example.com' WHERE username = 'grace'")
        .await;
    let (success, output) = site.run(&["upgrade-legacy", "--apply"]);
    assert!(
        !success && output.contains("ada@example.com: ada, grace"),
        "{output}"
    );
    site.sql("UPDATE users SET email = 'Grace@example.com' WHERE username = 'grace'")
        .await;

    // Something in the data that the new tables do not allow.
    site.sql("ALTER TABLE files ALTER COLUMN name TYPE text")
        .await;
    site.sql("UPDATE files SET name = repeat('x', 300) WHERE id = 5")
        .await;
    let (success, output) = site.run(&["upgrade-legacy", "--apply"]);
    assert!(!success && output.contains("exactly as it was"), "{output}");
    site.sql("UPDATE files SET name = 'notes.txt' WHERE id = 5")
        .await;
    assert_eq!(contents(&site).await, before);

    // Missing files are reported, but do not keep the others from being used.
    std::fs::remove_file(site.files().join(SMALL_FILES[0].0)).unwrap();
    let (success, output) = site.run(&["upgrade-legacy", "--apply"]);
    assert!(
        success && output.contains("Missing on the disk: 1\n  file 4: "),
        "{output}"
    );
    site.start();
    let ada = site.visitor();
    ada.sign_in("ada", PASSWORD).await.done();
    ada.download(4).await.fails(500, "OBJECT_UNAVAILABLE");
    ada.download(5).await.done();
}

/// Somebody already tried the first version in Rust on the old database. Its script skips
/// tables that exist, and psql goes on after a statement that does not fit.
#[tokio::test]
async fn leftovers_of_the_first_migration_do_not_get_in_the_way() {
    let mut site = fastapi_site().await;
    for statement in MIGRATOR.iter().next().unwrap().sql.split(';') {
        let _ = sqlx::raw_sql(statement).execute(&site.pool).await;
    }
    let left: Vec<String> = contents(&site).await;
    assert!(left
        .iter()
        .any(|table| table.starts_with("public.activity_log\n")));

    let (success, output) = site.run(&["upgrade-legacy", "--apply"]);
    assert!(success, "{output}");
    let mixed: Vec<String> = sqlx::query_scalar(
        "SELECT conname::text FROM pg_constraint
         JOIN pg_class child ON child.oid = conrelid JOIN pg_class parent ON parent.oid = confrelid
         WHERE child.relnamespace <> parent.relnamespace",
    )
    .fetch_all(&site.pool)
    .await
    .unwrap();
    assert_eq!(mixed, [""; 0], "old and new tables refer to each other");
    site.start();
    let ada = site.visitor();
    ada.sign_in("ada", PASSWORD).await.done();
    assert_eq!(ada.download(4).await.done().body, b"first version\n");
    ada.upload("new.txt", None, b"new").await;
}

/// Rows as the first migration allowed them, before there were rules for all of them.
const ROWS_OF_THE_FIRST_SCHEMA: &str = "
INSERT INTO users (id, username, email, password_hash) VALUES (1, 'ada', 'ada@example.com', '{hash}');
INSERT INTO files (id, owner_id, parent_id, name, storage_key, mime_type, size_bytes, checksum, is_folder, deleted_at)
VALUES (1, 1, NULL, 'Kept', 'folder-1', 'folder', 0, '', true, NULL),
       (2, 1, 1, 'kept.txt', 'key-2', 'text/plain', 4, 'c', false, NULL),
       (3, 1, 1, 'kept.txt', 'key-3', 'text/plain', 5, '', false, NULL),
       (4, 1, NULL, 'Deleted', 'folder-4', 'folder', 0, '', true, NOW()),
       (5, 1, 4, 'inside.txt', 'key-5', 'text/plain', 6, 'c', false, NULL);
INSERT INTO shares (file_id, owner_id, permissions, share_token) VALUES (2, 1, 'write', 'guessable');
SELECT setval('users_id_seq', 1), setval('files_id_seq', 5);
";

#[tokio::test]
async fn a_database_of_the_first_migration_is_upgraded_at_the_start() {
    use argon2::{password_hash::SaltString, Argon2, PasswordHasher};
    let salt = SaltString::from_b64("c29tZSBzYWx0IQ").unwrap();
    let hash = Argon2::default()
        .hash_password(PASSWORD.as_bytes(), &salt)
        .unwrap()
        .to_string();
    let first = MIGRATOR.iter().next().unwrap();

    // Once with the migration run by hand, and once by a program that kept track of it.
    for tracked in [false, true] {
        let mut site = Site::prepared(&[]).await;
        if tracked {
            let mut only_first = sqlx::migrate::Migrator::DEFAULT;
            only_first.migrations = vec![first.clone()].into();
            only_first.run(&site.pool).await.unwrap();
        } else {
            site.sql(&first.sql).await;
        }
        site.sql(&ROWS_OF_THE_FIRST_SCHEMA.replace("{hash}", &hash))
            .await;
        std::fs::create_dir_all(site.files().join("users/1/files")).unwrap();
        for (key, content) in [("key-2", "four"), ("key-3", "fives"), ("key-5", "sixsix")] {
            std::fs::write(site.files().join("users/1/files").join(key), content).unwrap();
        }

        // There are files, so the disk has to be confirmed first.
        let (success, output) = site.run(&["serve"]);
        assert!(!success && output.contains("adopt-storage"), "{output}");
        let (success, output) = site.run(&["adopt-storage"]);
        assert!(
            success && output.contains("3 of 3 files are there"),
            "{output}"
        );
        site.start();

        let ada = site.visitor();
        ada.sign_in("ada", PASSWORD).await.done();
        assert_eq!(ada.names(None).await, ["Kept"]);
        assert_eq!(ada.names(Some(1)).await, ["kept (3).txt", "kept.txt"]);
        assert_eq!(ada.download(2).await.done().body, b"four");
        assert_eq!(ada.download(3).await.done().body, b"fives");
        assert_eq!(ada.quota().await.used_bytes, 15);
        let trash: PaginatedResponse<TrashEntry> = ada.get(&paths::list_trash(1, 50)).await.ok();
        assert_eq!((trash.total, trash.items[0].contained_items), (1, 1));
        let restored: FileEntry = ada.post(&paths::file_restore(4), json!({})).await.ok();
        assert_eq!(ada.names(Some(restored.id)).await, ["inside.txt"]);
        // It said "write", and nobody knows who has the link.
        site.visitor()
            .get(&paths::share_access("guessable"))
            .await
            .fails(404, "SHARE_NOT_FOUND");
    }
}

#[tokio::test]
async fn an_unknown_database_is_left_alone() {
    let site = Site::prepared(&[]).await;
    site.sql("CREATE TABLE invoices (id INT); INSERT INTO invoices VALUES (1)")
        .await;
    let before = contents(&site).await;
    for command in [
        &["serve"][..],
        &["migrate"],
        &["upgrade-legacy", "--apply"],
        &["storage-audit"],
    ] {
        let (success, output) = site.run(command);
        assert!(
            !success && output.contains("Nothing was changed"),
            "{command:?}: {output}"
        );
    }
    let (_, output) = site.run(&["serve"]);
    assert!(
        output.contains("invoices") && output.contains("README.md"),
        "{output}"
    );
    assert_eq!(contents(&site).await, before);
    assert!(site.stored_paths().is_empty());

    // A database that a newer version has already changed.
    let site = Site::prepared(&[]).await;
    assert!(site.run(&["migrate"]).0);
    site.sql(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
         VALUES (999, 'future', true, '', 0)",
    )
    .await;
    let (success, output) = site.run(&["serve"]);
    assert!(!success && output.contains("newer version"), "{output}");
}
