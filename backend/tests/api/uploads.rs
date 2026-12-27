//! Uploads and downloads, including everything that can interrupt them.

use reqwest::Method;
use serde_json::{json, Value};
use shared::{paths, ChunkReceipt, FileEntry, UploadState, UploadStatusResponse};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use crate::support::{eventually, sample, sha256, Client, Reply, Site, CHUNK, PASSWORD};

/// Two whole chunks and a small rest.
const SIZE: usize = 2 * CHUNK + 137;

#[tokio::test]
async fn a_file_survives_interruptions_and_restarts_byte_for_byte() {
    let mut site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let outer = ada.folder("Projects", None).await;
    let inner = ada.folder("Résumé 2026", Some(outer.id)).await;
    let content = sample(SIZE, 1);

    let upload = ada.initiate("data.bin", Some(inner.id), SIZE).await;
    assert_eq!(
        (upload.chunk_size_bytes, upload.total_chunks),
        (CHUNK as i64, 3)
    );
    let receipt: ChunkReceipt = ada.chunk(upload.upload_id, 1, &content[..CHUNK]).await.ok();
    assert_eq!(
        (receipt.received_chunks, receipt.received_bytes),
        (1, CHUNK as i64)
    );
    let quota = ada.quota().await;
    assert_eq!((quota.used_bytes, quota.reserved_bytes), (0, SIZE as i64));

    site.crash();
    site.start();

    // The same session, and exactly what had been acknowledged.
    let status = status(&ada, upload.upload_id).await;
    assert_eq!(
        (status.status, status.received_bytes),
        (UploadState::Pending, CHUNK as i64)
    );
    assert_eq!(
        (status.size_bytes, status.parent_id),
        (SIZE as i64, Some(inner.id))
    );
    let received = &status.received_chunks;
    assert_eq!((received.len(), received[0].chunk_number), (1, 1));
    assert_eq!(received[0].sha256, sha256(&content[..CHUNK]));
    let unfinished: Vec<UploadStatusResponse> = ada.get(paths::UPLOADS).await.ok();
    assert_eq!(unfinished, [status]);
    // Nothing looks like a file yet.
    assert!(ada.names(Some(inner.id)).await.is_empty());

    // The rest arrives in the wrong order.
    ada.chunk(upload.upload_id, 3, &content[2 * CHUNK..])
        .await
        .done();
    ada.chunk(upload.upload_id, 2, &content[CHUNK..2 * CHUNK])
        .await
        .done();
    let file: FileEntry = ada.complete(upload.upload_id).await.ok();
    assert_eq!(
        (file.name.as_str(), file.size_bytes),
        ("data.bin", SIZE as i64)
    );
    assert_eq!(
        (file.parent_id, file.checksum.clone()),
        (Some(inner.id), Some(sha256(&content)))
    );

    site.crash();
    site.start();

    let ada = site.sign_in("ada").await;
    let listing = ada.list(Some(inner.id)).await;
    assert_eq!(listing.page.items, std::slice::from_ref(&file));
    let way: Vec<&str> = listing
        .breadcrumbs
        .iter()
        .map(|folder| folder.name.as_str())
        .collect();
    assert_eq!(way, ["Projects", "Résumé 2026"]);
    let download = ada.download(file.id).await.done();
    assert_eq!(download.body.len(), SIZE);
    assert_eq!(sha256(&download.body), sha256(&content));
    assert_eq!(download.header("content-length"), SIZE.to_string());

    // The layout on the disk is the one of the former version, and nothing else is left.
    let key: String = site
        .value("SELECT storage_key FROM files WHERE NOT is_folder")
        .await;
    let path = format!("users/{}/files/{key}", owner_id(&site).await);
    assert_eq!(site.stored_paths(), std::slice::from_ref(&path));
    assert_eq!(std::fs::read(site.files().join(path)).unwrap(), content);
    let quota = ada.quota().await;
    assert_eq!((quota.used_bytes, quota.reserved_bytes), (SIZE as i64, 0));
}

#[tokio::test]
async fn only_the_announced_chunks_are_accepted() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let content = sample(SIZE, 2);
    let id = ada.initiate("data.bin", None, SIZE).await.upload_id;

    for number in [0, -1, 4, i64::MAX] {
        ada.chunk(id, number, &content[..CHUNK])
            .await
            .fails(400, "CHUNK_OUT_OF_RANGE");
    }
    for (number, size) in [(1, 0), (1, CHUNK - 1), (1, CHUNK + 1), (3, 136), (3, CHUNK)] {
        ada.chunk(id, number, &content[..size])
            .await
            .fails(400, "CHUNK_SIZE_MISMATCH");
    }
    for query in [
        "",
        "?chunk_number=",
        "?chunk_number=one",
        "?chunk_number=1.5",
    ] {
        let path = format!("{}/chunk{query}", paths::upload(id));
        let request = ada
            .request(Method::POST, &path)
            .body(content[..CHUNK].to_vec());
        Reply::to(request).await.fails(400, "VALIDATION_ERROR");
    }
    ada.chunk(Uuid::new_v4(), 1, &content[..CHUNK])
        .await
        .fails(404, "UPLOAD_NOT_FOUND");
    ada.post(&format!("{}/not-an-id/complete", paths::UPLOADS), json!({}))
        .await
        .fails(404, "NOT_FOUND");
    assert_eq!(status(&ada, id).await.received_bytes, 0);
    assert!(site.stored_paths().is_empty(), "{:?}", site.stored_paths());

    // Without a length in advance, the bytes are counted as they arrive.
    for (size, code) in [
        (CHUNK - 1, "CHUNK_SIZE_MISMATCH"),
        (CHUNK + 1, "CHUNK_SIZE_MISMATCH"),
    ] {
        chunked(&ada, id, 1, content[..size].to_vec())
            .await
            .fails(400, code);
    }
    chunked(&ada, id, 1, content[..CHUNK].to_vec()).await.done();

    // Sending a chunk again is fine and counts once. Replacing it is not possible.
    let receipt: ChunkReceipt = ada.chunk(id, 1, &content[..CHUNK]).await.ok();
    assert_eq!(
        (receipt.received_chunks, receipt.received_bytes),
        (1, CHUNK as i64)
    );
    ada.chunk(id, 1, &content[1..=CHUNK])
        .await
        .fails(409, "CHUNK_CONFLICT");

    let error = ada.complete(id).await.fails(409, "UPLOAD_INCOMPLETE");
    assert_eq!(error.details, Some(json!({"missing_chunks": [2, 3]})));
    assert!(ada.names(None).await.is_empty());

    ada.chunk(id, 2, &content[CHUNK..2 * CHUNK]).await.done();
    ada.chunk(id, 3, &content[2 * CHUNK..]).await.done();
    let file: FileEntry = ada.complete(id).await.ok();
    assert_eq!(ada.download(file.id).await.done().body, content);
    ada.chunk(id, 1, &content[..CHUNK])
        .await
        .fails(409, "UPLOAD_ALREADY_COMPLETED");
}

#[tokio::test]
async fn many_requests_for_the_same_chunk_at_once() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let content = sample(CHUNK, 3);
    let id = ada.initiate("data.bin", None, CHUNK).await.upload_id;
    let replies = futures_util::future::join_all((0..8).map(|_| ada.chunk(id, 1, &content))).await;
    for reply in replies {
        let receipt: ChunkReceipt = reply.ok();
        assert_eq!(receipt.received_bytes, CHUNK as i64);
    }

    // Also completing: one file, counted once.
    let replies = futures_util::future::join_all((0..8).map(|_| ada.complete(id))).await;
    let files: Vec<FileEntry> = replies.into_iter().map(Reply::ok).collect();
    assert!(files.iter().all(|file| *file == files[0]));
    assert_eq!(ada.names(None).await, ["data.bin"]);
    assert_eq!(ada.quota().await.used_bytes, CHUNK as i64);
    assert_eq!(site.stored_paths().len(), 1);
    assert_eq!(status(&ada, id).await.file_id, Some(files[0].id));

    // Asking again after a restart gives the same answer, until the file is deleted.
    let again: FileEntry = ada.complete(id).await.ok();
    assert_eq!(again, files[0]);
    ada.delete(&paths::file(again.id)).await.done();
    ada.complete(id).await.fails(404, "NOT_FOUND");
}

#[tokio::test]
async fn an_empty_file_is_a_file() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let upload = ada.initiate("empty.txt", None, 0).await;
    assert_eq!(upload.total_chunks, 0);
    ada.chunk(upload.upload_id, 1, b"")
        .await
        .fails(400, "CHUNK_OUT_OF_RANGE");
    let file: FileEntry = ada.complete(upload.upload_id).await.ok();
    assert_eq!(file.checksum.as_deref(), Some(sha256(b"").as_str()));
    let download = ada.download(file.id).await.done();
    assert_eq!(
        (download.body.len(), download.header("content-length")),
        (0, "0")
    );
    // The app tries downloads out with the first byte, which this file does not have.
    let request = ada.request(Method::GET, &paths::file_download(file.id));
    let trial = Reply::to(request.header("range", "bytes=0-0")).await;
    assert_eq!((trial.status, trial.body.len()), (200, 0));
}

#[tokio::test]
async fn limits_are_checked_before_anything_is_sent() {
    let mut site = Site::started(&[
        ("AR3MIS_UPLOAD_MAX_SIZE_MB", "4"),
        ("AR3MIS_MAX_PENDING_UPLOADS_PER_USER", "3"),
    ])
    .await;
    let ada = site.register("ada").await;
    let megabyte = 1024 * 1024;
    assert_eq!(
        ada.session().await.features.upload_max_size_bytes,
        4 * megabyte
    );

    ada.try_initiate("a.bin", None, 4 * megabyte + 1)
        .await
        .fails(413, "FILE_TOO_LARGE");
    ada.try_initiate("a.bin", None, -1)
        .await
        .fails(422, "VALIDATION_ERROR");
    ada.try_initiate("a/b.bin", None, 1)
        .await
        .fails(422, "VALIDATION_ERROR");
    ada.try_initiate("a.bin", Some(999), 1)
        .await
        .fails(404, "PARENT_NOT_FOUND");
    let file = ada.upload("taken.bin", None, b"x").await;
    ada.try_initiate("a.bin", Some(file.id), 1)
        .await
        .fails(404, "PARENT_NOT_FOUND");
    ada.try_initiate("taken.bin", None, 1)
        .await
        .fails(409, "NAME_CONFLICT");

    // Together, uploads that run at the same time cannot get past the quota.
    site.sql("UPDATE user_storage SET quota_bytes = 5 * 1024 * 1024")
        .await;
    let attempts = futures_util::future::join_all(
        ["1.bin", "2.bin", "3.bin", "4.bin"].map(|name| ada.try_initiate(name, None, 2 * megabyte)),
    )
    .await;
    let (accepted, refused): (Vec<Reply>, Vec<Reply>) =
        attempts.into_iter().partition(|reply| reply.status == 201);
    assert_eq!((accepted.len(), refused.len()), (2, 2));
    for reply in refused {
        reply.fails(413, "QUOTA_EXCEEDED");
    }
    let quota = ada.quota().await;
    assert_eq!(
        (quota.reserved_bytes, quota.available_bytes),
        (4 * megabyte, megabyte - 1)
    );

    // Exactly what is left still fits.
    ada.try_initiate("rest.bin", None, megabyte)
        .await
        .fails(413, "QUOTA_EXCEEDED");
    let last = ada
        .try_initiate("rest.bin", None, megabyte - 1)
        .await
        .done();
    ada.try_initiate("more.bin", None, 0)
        .await
        .fails(429, "TOO_MANY_UPLOADS");

    // Giving one up makes room again.
    let last: Value = last.ok();
    let id: Uuid = last["upload_id"].as_str().unwrap().parse().unwrap();
    ada.delete(&paths::upload(id)).await.done();
    assert_eq!(ada.quota().await.available_bytes, megabyte - 1);

    // A quota that was lowered in the meantime is found at the end.
    let accepted: Value = accepted.into_iter().next().unwrap().ok();
    let id: Uuid = accepted["upload_id"].as_str().unwrap().parse().unwrap();
    let content = sample(2 * CHUNK, 4);
    ada.chunk(id, 1, &content[..CHUNK]).await.done();
    ada.chunk(id, 2, &content[CHUNK..]).await.done();
    site.sql("UPDATE user_storage SET quota_bytes = 1024 * 1024")
        .await;
    ada.complete(id).await.fails(413, "QUOTA_EXCEEDED");
    assert_eq!(ada.quota().await.used_bytes, 1);
    site.sql("UPDATE user_storage SET quota_bytes = 5 * 1024 * 1024")
        .await;
    ada.complete(id).await.done();
    assert_eq!(ada.quota().await.used_bytes, 2 * megabyte + 1);

    // More has to stay free than there is on the disk.
    site.set("AR3MIS_STORAGE_MIN_FREE_MB", "1048576");
    site.restart();
    ada.try_initiate("b.bin", None, 1)
        .await
        .fails(507, "INSUFFICIENT_STORAGE");
}

#[tokio::test]
async fn uploads_can_be_cancelled_and_expire() {
    let mut site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let content = sample(SIZE, 5);

    let id = ada.initiate("data.bin", None, SIZE).await.upload_id;
    ada.chunk(id, 1, &content[..CHUNK]).await.done();
    assert_eq!(site.stored_paths(), [format!(".uploads/{id}/1.part")]);
    ada.delete(&paths::upload(id)).await.done();
    assert!(site.stored_paths().is_empty());
    ada.get(&paths::upload_status(id))
        .await
        .fails(404, "UPLOAD_NOT_FOUND");
    ada.delete(&paths::upload(id))
        .await
        .fails(404, "UPLOAD_NOT_FOUND");
    assert_eq!(ada.quota().await.reserved_bytes, 0);

    let id = ada.initiate("data.bin", None, SIZE).await.upload_id;
    ada.chunk(id, 1, &content[..CHUNK]).await.done();
    site.sql("UPDATE upload_sessions SET expires_at = NOW()")
        .await;
    ada.chunk(id, 2, &content[CHUNK..2 * CHUNK])
        .await
        .fails(404, "UPLOAD_NOT_FOUND");
    ada.complete(id).await.fails(404, "UPLOAD_NOT_FOUND");
    assert_eq!(ada.quota().await.reserved_bytes, 0);
    // Housekeeping starts together with the server. It also finds what nobody knows.
    let stray = site
        .files()
        .join(".uploads")
        .join(Uuid::new_v4().to_string());
    std::fs::create_dir(&stray).unwrap();
    std::fs::write(stray.join("1.part"), "left over").unwrap();
    let running = ada.initiate("running.bin", None, SIZE).await.upload_id;
    ada.chunk(running, 1, &content[..CHUNK]).await.done();
    site.restart();
    let expected = [format!(".uploads/{running}/1.part")];
    eventually("removing old uploads", async || {
        site.stored_paths() == expected
    })
    .await;
    assert_eq!(
        site.value::<i64>("SELECT COUNT(*) FROM upload_sessions")
            .await,
        1
    );

    // Too late: this is a file now, which is deleted like one.
    let file = ada.upload("small.txt", None, b"small").await;
    let id = site
        .value::<Uuid>("SELECT id FROM upload_sessions WHERE completed_at IS NOT NULL")
        .await;
    ada.delete(&paths::upload(id))
        .await
        .fails(409, "UPLOAD_ALREADY_COMPLETED");
    ada.download(file.id).await.done();
}

#[tokio::test]
async fn a_failed_disk_write_is_not_acknowledged() {
    let mut site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let content = sample(SIZE, 6);
    let id = ada.initiate("data.bin", None, SIZE).await.upload_id;

    // Smaller than a chunk, so writing it fails in the middle.
    site.stop();
    site.start_with_file_size_limit(CHUNK / 2);
    ada.chunk(id, 1, &content[..CHUNK])
        .await
        .fails(500, "INTERNAL_ERROR");
    assert_eq!(status(&ada, id).await.received_bytes, 0);
    assert!(site.stored_paths().is_empty(), "{:?}", site.stored_paths());

    // Enough for every chunk, but not for the whole file.
    site.stop();
    site.start_with_file_size_limit(CHUNK + CHUNK / 2);
    for (number, chunk) in (1..).zip(content.chunks(CHUNK)) {
        ada.chunk(id, number, chunk).await.done();
    }
    ada.complete(id).await.fails(500, "INTERNAL_ERROR");
    assert!(ada.names(None).await.is_empty());
    let quota = ada.quota().await;
    assert_eq!((quota.used_bytes, quota.reserved_bytes), (0, SIZE as i64));
    assert_eq!(site.stored_paths().len(), 3, "{:?}", site.stored_paths());

    // Once the disk works again, nothing has to be sent twice.
    site.stop();
    site.start();
    let file: FileEntry = ada.complete(id).await.ok();
    assert_eq!(ada.download(file.id).await.done().body, content);
    assert_eq!(site.stored_paths().len(), 1);
}

#[tokio::test]
async fn a_failing_database_leaves_no_phantom_file() {
    let mut site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let content = sample(SIZE, 7);
    let id = ada.initiate("data.bin", None, SIZE).await.upload_id;
    for (number, chunk) in (1..).zip(content.chunks(CHUNK)) {
        ada.chunk(id, number, chunk).await.done();
    }
    site.sql(
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql AS
             $$ BEGIN RAISE EXCEPTION 'refused by the test'; END $$;",
    )
    .await;

    // The second one only fails at the very end, when the content is in place already.
    for trigger in [
        "CREATE TRIGGER refuse BEFORE INSERT ON files FOR EACH ROW EXECUTE FUNCTION refuse()",
        "CREATE CONSTRAINT TRIGGER refuse AFTER INSERT ON files
             DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION refuse()",
    ] {
        site.sql(trigger).await;
        ada.complete(id).await.fails(500, "INTERNAL_ERROR");
        assert!(ada.names(None).await.is_empty());
        assert_eq!(ada.quota().await.used_bytes, 0);
        assert_eq!(status(&ada, id).await.received_chunks.len(), 3);
        site.sql("DROP TRIGGER refuse ON files").await;
        // A restart in this state changes nothing.
        site.crash();
        site.start();
    }

    let file: FileEntry = ada.complete(id).await.ok();
    assert_eq!(ada.download(file.id).await.done().body, content);
    assert_eq!(ada.quota().await.used_bytes, SIZE as i64);
    assert_eq!(site.stored_paths().len(), 1);

    // If it is given up instead, the content that was already in place goes as well.
    let id = ada.initiate("other.bin", None, 5).await.upload_id;
    ada.chunk(id, 1, b"other").await.done();
    site.sql(
        "CREATE CONSTRAINT TRIGGER refuse AFTER INSERT ON files
             DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION refuse()",
    )
    .await;
    ada.complete(id).await.fails(500, "INTERNAL_ERROR");
    assert_eq!(site.stored_paths().len(), 3, "{:?}", site.stored_paths());
    ada.delete(&paths::upload(id)).await.done();
    assert_eq!(site.stored_paths().len(), 1);
}

#[tokio::test]
async fn damage_on_the_disk_is_noticed_and_repaired() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let content = sample(SIZE, 8);
    let id = ada.initiate("data.bin", None, SIZE).await.upload_id;
    for (number, chunk) in (1..).zip(content.chunks(CHUNK)) {
        ada.chunk(id, number, chunk).await.done();
    }
    let part = |number: i64| site.files().join(format!(".uploads/{id}/{number}.part"));
    let mut damaged = content[CHUNK..2 * CHUNK].to_vec();
    damaged[1000] ^= 1;
    std::fs::write(part(2), damaged).unwrap();
    std::fs::remove_file(part(3)).unwrap();

    let error = ada.complete(id).await.fails(409, "CHUNK_DAMAGED");
    assert_eq!(error.details, Some(json!({"chunks": [2, 3]})));
    assert!(ada.names(None).await.is_empty());
    assert_eq!(status(&ada, id).await.received_bytes, CHUNK as i64);

    ada.chunk(id, 2, &content[CHUNK..2 * CHUNK]).await.done();
    ada.chunk(id, 3, &content[2 * CHUNK..]).await.done();
    let file: FileEntry = ada.complete(id).await.ok();
    assert_eq!(ada.download(file.id).await.done().body, content);

    // Later damage must not look like a successful download.
    let key: String = site.value("SELECT storage_key FROM files").await;
    let object = site
        .files()
        .join(format!("users/{}/files/{key}", owner_id(&site).await));
    std::fs::write(&object, &content[..SIZE - 1]).unwrap();
    ada.download(file.id).await.fails(500, "OBJECT_UNAVAILABLE");
    std::fs::remove_file(&object).unwrap();
    ada.download(file.id).await.fails(500, "OBJECT_UNAVAILABLE");
    // The entry stays, so that the file can be restored from a backup.
    assert_eq!(ada.names(None).await, ["data.bin"]);
    std::fs::write(&object, &content).unwrap();
    ada.download(file.id).await.done();
}

#[tokio::test]
async fn the_destination_may_change_while_an_upload_is_running() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let folder = ada.folder("Documents", None).await;
    let id = ada
        .initiate("notes.txt", Some(folder.id), 5)
        .await
        .upload_id;
    ada.chunk(id, 1, b"first").await.done();
    ada.upload("notes.txt", Some(folder.id), b"faster").await;

    ada.complete(id).await.fails(409, "NAME_CONFLICT");
    ada.delete(&paths::file(folder.id)).await.done();
    ada.complete(id).await.fails(404, "PARENT_NOT_FOUND");
    ada.upload("notes.txt", None, b"other").await;
    let path = paths::upload_complete(id);
    let complete = |body: Value| ada.post(&path, body);
    complete(json!({"parent_id": null}))
        .await
        .fails(409, "NAME_CONFLICT");
    complete(json!({"parent_id": "top"}))
        .await
        .fails(400, "VALIDATION_ERROR");
    // The content does not have to be sent again.
    let file: FileEntry = complete(json!({"parent_id": null, "on_conflict": "rename"}))
        .await
        .ok();
    assert_eq!(
        (file.name.as_str(), file.parent_id),
        ("notes (1).txt", None)
    );
    assert_eq!(ada.download(file.id).await.done().body, b"first");
}

#[tokio::test]
async fn uploads_belong_to_one_user() {
    let site = Site::started(&[]).await;
    let (ada, grace, visitor) = (
        site.register("ada").await,
        site.register("grace").await,
        site.visitor(),
    );
    let id = ada.initiate("data.bin", None, 5).await.upload_id;
    for (client, status, code) in [
        (&grace, 404, "UPLOAD_NOT_FOUND"),
        (&visitor, 401, "UNAUTHENTICATED"),
    ] {
        client.chunk(id, 1, b"hello").await.fails(status, code);
        client
            .get(&paths::upload_status(id))
            .await
            .fails(status, code);
        client.complete(id).await.fails(status, code);
        client.delete(&paths::upload(id)).await.fails(status, code);
    }
    let uploads: Vec<UploadStatusResponse> = grace.get(paths::UPLOADS).await.ok();
    assert!(uploads.is_empty());
    let folder = ada.folder("Private", None).await;
    grace
        .try_initiate("data.bin", Some(folder.id), 5)
        .await
        .fails(404, "PARENT_NOT_FOUND");

    ada.chunk(id, 1, b"hello").await.done();
    ada.complete(id).await.done();
}

#[tokio::test]
async fn a_connection_that_breaks_leaves_nothing_behind() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let content = sample(CHUNK, 9);
    let id = ada.initiate("data.bin", None, CHUNK).await.upload_id;

    let mut stream = tokio::net::TcpStream::connect(ada.address()).await.unwrap();
    let head = format!(
        "POST /api/v1{} HTTP/1.1\r\nHost: {}\r\nCookie: {}\r\nX-CSRF-Token: {}\r\nContent-Length: {CHUNK}\r\n\r\n",
        paths::upload_chunk(id, 1),
        ada.address(),
        ada.cookies(paths::UPLOADS),
        ada.csrf(),
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(&content[..CHUNK / 2]).await.unwrap();
    eventually("receiving the first half", async || {
        !site.stored_paths().is_empty()
    })
    .await;
    assert!(site.stored_paths()[0].ends_with(".tmp"));
    drop(stream);

    eventually("removing the half chunk", async || {
        site.stored_paths().is_empty()
    })
    .await;
    assert_eq!(status(&ada, id).await.received_bytes, 0);
    ada.chunk(id, 1, &content).await.done();
    ada.complete(id).await.done();
}

#[tokio::test]
async fn large_files_do_not_need_much_memory() {
    let site = Site::started(&[("AR3MIS_UPLOAD_CHUNK_SIZE_MB", "32")]).await;
    let ada = site.register("ada").await;
    let content = sample(96 * 1024 * 1024 + 1, 10);
    let before = site.memory_peak_bytes();

    let file = ada.upload("large.bin", None, &content).await;
    assert_eq!(file.checksum, Some(sha256(&content)));
    // Somebody who asks for the file and then takes their time.
    let mut slow = tokio::net::TcpStream::connect(ada.address()).await.unwrap();
    let head = format!(
        "GET /api/v1{} HTTP/1.1\r\nHost: {}\r\nCookie: {}\r\nConnection: close\r\n\r\n",
        paths::file_download(file.id),
        ada.address(),
        ada.cookies(paths::FILES),
    );
    slow.write_all(head.as_bytes()).await.unwrap();
    assert_eq!(
        sha256(&ada.download(file.id).await.done().body),
        sha256(&content)
    );
    let mut received = Vec::new();
    slow.read_to_end(&mut received).await.unwrap();
    assert!(received.ends_with(&content));

    let grown = site.memory_peak_bytes().saturating_sub(before) / 1024 / 1024;
    assert!(
        grown < 32,
        "the server needed {grown} MB for a file of 96 MB"
    );
}

#[tokio::test]
async fn downloads_have_the_right_name_and_can_be_continued() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let content = sample(100_000, 11);
    let name = "Größe \"1\"; हिंदी.html";
    let file = ada.upload(name, None, &content).await;
    assert_eq!(file.mime_type, "text/html");

    let reply = ada.download(file.id).await.done();
    let disposition = reply.header("content-disposition");
    assert!(
        disposition.starts_with("attachment; filename=\""),
        "{disposition}"
    );
    assert!(
        disposition.contains("filename*=UTF-8''Gr%C3%B6%C3%9Fe%20%221%22%3B%20"),
        "{disposition}"
    );
    // Uploaded pages must not run as part of this website.
    assert_eq!(reply.header("content-type"), "text/html");
    assert_eq!(reply.header("x-content-type-options"), "nosniff");
    assert!(reply.header("content-security-policy").contains("sandbox"));
    assert_eq!(reply.header("cache-control"), "no-store");
    assert_eq!(reply.header("accept-ranges"), "bytes");

    let range = |range: &'static str| {
        let request = ada.request(Method::GET, &paths::file_download(file.id));
        Reply::to(request.header("range", range))
    };
    let part = range("bytes=99990-").await;
    assert_eq!(
        (part.status, part.header("content-range")),
        (206, "bytes 99990-99999/100000")
    );
    assert_eq!(part.body, content[99_990..]);
    assert_eq!(range("bytes=0-9").await.body, content[..10]);
    assert_eq!(range("bytes=100000-").await.status, 416);
    let head = ada
        .send(Method::HEAD, &paths::file_download(file.id), None)
        .await
        .done();
    assert_eq!(
        (head.body.len(), head.header("content-length")),
        (0, "100000")
    );

    let folder = ada.folder("Folder", None).await;
    ada.download(folder.id).await.fails(404, "NOT_FOUND");
}

#[tokio::test]
async fn interrupted_by_a_regular_restart() {
    let mut site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    // A download nobody reads must not keep the server from stopping.
    let file = ada.upload("data.bin", None, &sample(8 * CHUNK, 12)).await;
    let mut stream = tokio::net::TcpStream::connect(ada.address()).await.unwrap();
    let head = format!(
        "GET /api/v1{} HTTP/1.1\r\nHost: {}\r\nCookie: {}\r\n\r\n",
        paths::file_download(file.id),
        ada.address(),
        ada.cookies(paths::FILES),
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.read_u8().await.unwrap();
    let started = std::time::Instant::now();
    site.stop();
    // Docker kills it after ten seconds.
    assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
    site.start();
    site.visitor().sign_in("ada", PASSWORD).await.done();
    ada.download(file.id).await.done();
}

/// Access expires in the middle of every long upload. The answer has to get through to a
/// client that is still busy sending, or it would mistake it for a lost connection.
#[tokio::test]
async fn refused_chunks_are_answered_after_they_were_sent() {
    let site = Site::started(&[("AR3MIS_UPLOAD_CHUNK_SIZE_MB", "16")]).await;
    let ada = site.register("ada").await;
    let content = sample(16 * CHUNK, 13);
    let id = ada
        .initiate("data.bin", None, content.len())
        .await
        .upload_id;
    for _ in 0..5 {
        site.visitor()
            .chunk(id, 1, &content)
            .await
            .fails(401, "UNAUTHENTICATED");
    }
    let token = ada.csrf();
    ada.use_csrf("wrong");
    ada.chunk(id, 1, &content).await.fails(403, "CSRF_INVALID");
    ada.use_csrf(&token);
    let request = ada.request(Method::POST, &paths::upload_chunk(id, 1));
    let request = request.header("origin", "https://evil.example");
    Reply::to(request.body(content.clone()))
        .await
        .fails(403, "ORIGIN_NOT_ALLOWED");
    assert_eq!(status(&ada, id).await.received_bytes, 0);
    ada.chunk(id, 1, &content).await.done();
}

// Helpers ---------------------------------------------------------------------------------

async fn status(client: &Client, id: Uuid) -> UploadStatusResponse {
    client.get(&paths::upload_status(id)).await.ok()
}

async fn owner_id(site: &Site) -> i64 {
    site.value("SELECT id FROM users ORDER BY id LIMIT 1").await
}

/// Sends a chunk without saying how long it is.
async fn chunked(client: &Client, id: Uuid, number: i64, bytes: Vec<u8>) -> Reply {
    let pieces: Vec<std::io::Result<Vec<u8>>> = bytes
        .chunks(100_000)
        .map(|piece| Ok(piece.to_vec()))
        .collect();
    let body = reqwest::Body::wrap_stream(futures_util::stream::iter(pieces));
    let request = client
        .request(Method::POST, &paths::upload_chunk(id, number))
        .body(body);
    Reply::to(request).await
}
