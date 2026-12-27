//! Folders, names, moving, the trash, and that nobody else can get at any of it.

use reqwest::Method;
use serde_json::json;
use shared::{paths, Breadcrumb, FileEntry, FolderListing, PaginatedResponse, TrashEntry};

use crate::support::{sample, Client, Reply, Site};

#[tokio::test]
async fn folders_can_be_browsed() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let listing = ada.list(None).await;
    assert_eq!((listing.page.total, listing.page.total_pages), (0, 0));

    let outer = ada.folder("Outer", None).await;
    let inner = ada.folder("Inner", Some(outer.id)).await;
    ada.upload("b.txt", None, b"b").await;
    ada.upload("A.txt", None, b"a").await;
    ada.upload("deep.txt", Some(inner.id), b"deep").await;

    // Folders first, then by name. Nothing of the subfolders is mixed in or counted.
    assert_eq!(ada.names(None).await, ["Outer", "A.txt", "b.txt"]);
    assert_eq!(ada.list(None).await.page.total, 3);
    assert_eq!(ada.names(Some(outer.id)).await, ["Inner"]);
    let listing = ada.list(Some(inner.id)).await;
    assert_eq!(listing.page.items[0].name, "deep.txt");
    let way = [
        Breadcrumb {
            id: outer.id,
            name: "Outer".into(),
        },
        Breadcrumb {
            id: inner.id,
            name: "Inner".into(),
        },
    ];
    assert_eq!(listing.breadcrumbs, way);

    let page = |number, size, folders_only| {
        let ada = &ada;
        async move {
            let path = paths::list_files(None, number, size, folders_only);
            ada.get(&path).await.ok::<FolderListing>().page
        }
    };
    let second = page(2, 2, false).await;
    assert_eq!((second.total, second.total_pages, second.page), (3, 2, 2));
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].name, "b.txt");
    assert!(page(3, 2, false).await.items.is_empty());
    assert_eq!(page(1, 50, true).await.total, 1);

    for query in [
        "page=0",
        "page=-1",
        "page_size=0",
        "page_size=201",
        "page=x",
        "parent_id=x",
    ] {
        ada.get(&format!("{}?{query}", paths::FILES))
            .await
            .fails(400, "VALIDATION_ERROR");
    }
    let file = ada.list(None).await.page.items[1].id;
    for id in [file, 999_999] {
        ada.get(&paths::list_files(Some(id), 1, 50, false))
            .await
            .fails(404, "NOT_FOUND");
    }
}

#[tokio::test]
async fn names_are_unique_within_a_folder() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let folder = ada.folder("Documents", None).await;
    let create = |name: &str| ada.post(paths::FILES_FOLDER, json!({"name": name}));
    create("Documents").await.fails(409, "NAME_CONFLICT");
    ada.try_initiate("Documents", None, 1)
        .await
        .fails(409, "NAME_CONFLICT");
    // Different on this server, and also elsewhere than in this folder.
    create("documents").await.done();
    ada.folder("Documents", Some(folder.id)).await;

    for name in [
        "",
        "   ",
        ".",
        "..",
        "a/b",
        "a\\b",
        "a\nb",
        "\u{0}",
        &"x".repeat(256),
    ] {
        create(name).await.fails(422, "VALIDATION_ERROR");
    }
    let long = format!("{}.txt", "ü".repeat(251));
    let file = ada.upload(&long, None, b"long").await;
    assert_eq!(file.name, long);
    let body = json!({"filename": long, "size_bytes": 0, "on_conflict": "rename"});
    let upload: serde_json::Value = ada.post(paths::UPLOADS_INITIATE, body).await.ok();
    let id = upload["upload_id"].as_str().unwrap().parse().unwrap();
    let second: FileEntry = ada.complete(id).await.ok();
    assert_eq!(second.name, format!("{} (1).txt", "ü".repeat(247)));

    // At the same moment as well.
    let replies = futures_util::future::join_all((0..5).map(|_| create("Same"))).await;
    assert_eq!(
        replies.iter().filter(|reply| reply.status == 201).count(),
        1
    );
    for reply in replies.into_iter().filter(|reply| reply.status != 201) {
        reply.fails(409, "NAME_CONFLICT");
    }
}

#[tokio::test]
async fn items_can_be_renamed_and_moved() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let a = ada.folder("a", None).await;
    let b = ada.folder("b", Some(a.id)).await;
    let c = ada.folder("c", Some(b.id)).await;
    let content = sample(1000, 1);
    let file = ada.upload("file.txt", Some(c.id), &content).await;
    let client = &ada;
    let update = |id: i64, body: serde_json::Value| async move {
        client.patch(&paths::file(id), body).await
    };

    let renamed: FileEntry = update(file.id, json!({"name": "new.txt"})).await.ok();
    assert_eq!(
        (renamed.name.as_str(), renamed.parent_id),
        ("new.txt", Some(c.id))
    );
    let moved: FileEntry = update(file.id, json!({"parent_id": null})).await.ok();
    assert_eq!((moved.name.as_str(), moved.parent_id), ("new.txt", None));
    let both: FileEntry = update(file.id, json!({"name": "x", "parent_id": b.id}))
        .await
        .ok();
    assert_eq!((both.name.as_str(), both.parent_id), ("x", Some(b.id)));
    assert_eq!(ada.names(Some(b.id)).await, ["c", "x"]);
    assert_eq!(ada.download(file.id).await.done().body, content);

    for target in [a.id, b.id, c.id] {
        update(a.id, json!({"parent_id": target}))
            .await
            .fails(409, "FOLDER_CYCLE");
    }
    update(c.id, json!({"parent_id": file.id}))
        .await
        .fails(404, "PARENT_NOT_FOUND");
    update(c.id, json!({"parent_id": 999_999}))
        .await
        .fails(404, "PARENT_NOT_FOUND");
    update(c.id, json!({"name": "x"}))
        .await
        .fails(409, "NAME_CONFLICT");
    update(c.id, json!({"name": "a", "parent_id": null}))
        .await
        .fails(409, "NAME_CONFLICT");
    update(c.id, json!({"name": "../c"}))
        .await
        .fails(422, "VALIDATION_ERROR");
    update(c.id, json!({})).await.fails(422, "VALIDATION_ERROR");
    update(999_999, json!({"name": "y"}))
        .await
        .fails(404, "NOT_FOUND");
    // To what it already is.
    update(c.id, json!({"name": "c", "parent_id": b.id}))
        .await
        .done();

    // Two moves that are fine one by one, but would lose both folders together.
    let x = ada.folder("x", None).await;
    let y = ada.folder("y", None).await;
    let (one, two) = tokio::join!(
        update(x.id, json!({"parent_id": y.id})),
        update(y.id, json!({"parent_id": x.id})),
    );
    let mut statuses = [one.status, two.status];
    statuses.sort();
    assert_eq!(statuses, [200, 409]);
}

#[tokio::test]
async fn deleted_items_can_be_restored_until_they_are_removed() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let folder = ada.folder("Photos", None).await;
    let inner = ada.folder("2026", Some(folder.id)).await;
    let content = sample(5000, 1);
    let photo = ada.upload("one.jpg", Some(inner.id), &content).await;
    let early = ada
        .upload("early.jpg", Some(inner.id), &sample(700, 2))
        .await;
    ada.upload("kept.txt", None, b"kept").await;

    // One file on its own first, then the folder with everything in it.
    ada.delete(&paths::file(early.id)).await.done();
    ada.delete(&paths::file(folder.id)).await.done();
    assert_eq!(ada.names(None).await, ["kept.txt"]);
    for id in [folder.id, inner.id, photo.id] {
        ada.get(&paths::file(id)).await.fails(404, "NOT_FOUND");
        ada.delete(&paths::file(id)).await.fails(404, "NOT_FOUND");
    }
    ada.download(photo.id).await.fails(404, "NOT_FOUND");
    ada.patch(&paths::file(photo.id), json!({"name": "x"}))
        .await
        .fails(404, "NOT_FOUND");
    ada.try_initiate("new.jpg", Some(inner.id), 1)
        .await
        .fails(404, "PARENT_NOT_FOUND");

    let trash = trash(&ada).await;
    let names: Vec<&str> = trash
        .items
        .iter()
        .map(|item| item.entry.name.as_str())
        .collect();
    assert_eq!((names, trash.total), (vec!["Photos", "early.jpg"], 2));
    assert_eq!(
        (
            trash.items[0].total_size_bytes,
            trash.items[0].contained_items
        ),
        (5000, 2)
    );
    let days = (trash.items[0].purge_at.unwrap() - trash.items[0].deleted_at).num_days();
    assert_eq!(days, 30);
    // The space is only free once they are gone for good.
    let quota = ada.quota().await;
    assert_eq!((quota.used_bytes, quota.trashed_bytes), (5704, 5700));

    // The name is in use again, and the folder of the other file does not exist.
    ada.folder("Photos", None).await;
    let restored: FileEntry = ada
        .post(&paths::file_restore(early.id), json!({}))
        .await
        .ok();
    assert_eq!(
        (restored.name.as_str(), restored.parent_id),
        ("early.jpg", None)
    );
    let restored: FileEntry = ada
        .post(&paths::file_restore(folder.id), json!({}))
        .await
        .ok();
    assert_eq!(restored.name, "Photos (1)");
    assert_eq!(ada.names(Some(inner.id)).await, ["one.jpg"]);
    assert_eq!(ada.download(photo.id).await.done().body, content);
    assert_eq!(ada.quota().await.trashed_bytes, 0);
    for id in [folder.id, photo.id, 999_999] {
        ada.post(&paths::file_restore(id), json!({}))
            .await
            .fails(404, "NOT_FOUND");
        ada.delete(&paths::file_permanent(id))
            .await
            .fails(404, "NOT_FOUND");
    }

    // For good: only what was asked for, on the disk and in the usage.
    assert_eq!(site.stored_paths().len(), 3);
    ada.delete(&paths::file(folder.id)).await.done();
    ada.delete(&paths::file(early.id)).await.done();
    // Only the deleted folder itself is in the trash, not each item in it.
    ada.delete(&paths::file_permanent(photo.id))
        .await
        .fails(404, "NOT_FOUND");
    ada.delete(&paths::file_permanent(folder.id)).await.done();
    assert_eq!(ada.quota().await.used_bytes, 704);
    assert_eq!(site.stored_paths().len(), 2);
    ada.delete(paths::FILES_TRASH).await.done();
    assert_eq!(ada.quota().await.used_bytes, 4);
    assert_eq!(site.stored_paths().len(), 1);
    assert_eq!(self::trash(&ada).await.total, 0);
    ada.delete(paths::FILES_TRASH).await.done();
    assert_eq!(ada.names(None).await, ["Photos", "kept.txt"]);
}

#[tokio::test]
async fn old_trash_is_emptied_and_failed_removals_are_repeated() {
    let mut site = Site::started(&[("AR3MIS_TRASH_RETENTION_DAYS", "7")]).await;
    let ada = site.register("ada").await;
    let old = ada.upload("old.txt", None, b"old").await;
    let recent = ada.upload("recent.txt", None, b"recent").await;
    ada.delete(&paths::file(old.id)).await.done();
    ada.delete(&paths::file(recent.id)).await.done();
    site.sql(&format!(
        "UPDATE files SET deleted_at = NOW() - INTERVAL '8 days' WHERE id = {}",
        old.id
    ))
    .await;
    // As if the server had crashed between deleting a row and its content.
    let owner: i64 = site.value("SELECT id FROM users").await;
    let left = format!("users/{owner}/files/left-over");
    std::fs::write(site.files().join(&left), "left over").unwrap();
    site.sql(&format!(
        "INSERT INTO object_deletions VALUES ('left-over', {owner})"
    ))
    .await;

    site.restart();
    crate::support::eventually("emptying old trash", async || {
        site.stored_paths().len() == 1 && ada.quota().await.used_bytes == 6
    })
    .await;
    assert_eq!(trash(&ada).await.items[0].entry.id, recent.id);
    assert_eq!(
        site.value::<i64>("SELECT COUNT(*) FROM object_deletions")
            .await,
        0
    );

    // Kept until the user decides otherwise.
    site.sql("UPDATE files SET deleted_at = NOW() - INTERVAL '1000 days'")
        .await;
    site.set("AR3MIS_TRASH_RETENTION_DAYS", "0");
    site.restart();
    assert_eq!(ada.session().await.features.trash_retention_days, None);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let trash = trash(&ada).await;
    assert_eq!((trash.total, trash.items[0].purge_at), (1, None));
}

/// Every address that names something, called by another user and by nobody.
#[tokio::test]
async fn nobody_else_can_see_or_change_anything() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let grace = site.register("grace").await;
    let visitor = site.visitor();
    let folder = ada.folder("Private", None).await;
    let file = ada.upload("secret.txt", Some(folder.id), b"secret").await;
    let trashed = ada.upload("trashed.txt", None, b"trashed").await;
    ada.delete(&paths::file(trashed.id)).await.done();
    let own = grace.upload("own.txt", None, b"own").await;
    let public = json!({"file_id": file.id, "access": "public"});
    let share: shared::ShareResponse = ada.post(paths::SHARES, public.clone()).await.ok();
    let before = (ada.list(Some(folder.id)).await, ada.quota().await);

    let to_folder = json!({"parent_id": folder.id});
    for (method, path, body) in [
        (
            Method::GET,
            paths::list_files(Some(folder.id), 1, 50, false),
            None,
        ),
        (Method::GET, paths::file(file.id), None),
        (Method::GET, paths::file_download(file.id), None),
        (Method::HEAD, paths::file_download(file.id), None),
        (
            Method::PATCH,
            paths::file(file.id),
            Some(json!({"name": "stolen.txt"})),
        ),
        (Method::PATCH, paths::file(own.id), Some(to_folder.clone())),
        (Method::DELETE, paths::file(file.id), None),
        (Method::DELETE, paths::file(folder.id), None),
        (Method::POST, paths::file_restore(trashed.id), None),
        (Method::DELETE, paths::file_permanent(trashed.id), None),
        (
            Method::POST,
            paths::FILES_FOLDER.into(),
            Some(json!({"name": "x", "parent_id": folder.id})),
        ),
        (Method::POST, paths::SHARES.into(), Some(public)),
        (Method::DELETE, paths::share(share.id), None),
    ] {
        for (client, expected) in [(&grace, 404), (&visitor, 401)] {
            let reply = client.send(method.clone(), &path, body.clone()).await;
            assert_eq!(reply.status, expected, "{method} {path}: {}", reply.text());
            // Neither names nor the difference between "not yours" and "not there".
            assert!(
                !reply.text().contains("secret"),
                "{method} {path}: {}",
                reply.text()
            );
        }
    }
    for path in [
        paths::FILES,
        paths::FILES_QUOTA,
        paths::FILES_TRASH,
        paths::UPLOADS,
        paths::SHARES,
        paths::SHARES_RECEIVED,
        paths::AUTH_ME,
        paths::AUTH_SESSIONS,
    ] {
        visitor.get(path).await.fails(401, "UNAUTHENTICATED");
    }
    assert_eq!(trash(&grace).await.total, 0);
    grace.delete(paths::FILES_TRASH).await.done();
    let shares: Vec<shared::ShareResponse> = grace.get(paths::SHARES).await.ok();
    assert!(shares.is_empty());
    assert_eq!(grace.names(None).await, ["own.txt"]);

    assert_eq!((ada.list(Some(folder.id)).await, ada.quota().await), before);
    assert_eq!(ada.download(file.id).await.done().body, b"secret");
    ada.post(&paths::file_restore(trashed.id), json!({}))
        .await
        .done();
}

#[tokio::test]
async fn answers_do_not_reveal_internals() {
    let site = Site::started(&[("AR3MIS_LOG_LEVEL", "debug")]).await;
    let ada = site.register("ada").await;
    let file = ada.upload("a.txt", None, b"content").await;
    let key: String = site.value("SELECT storage_key FROM files").await;
    let hash: String = site.value("SELECT password_hash FROM users").await;
    let root = site.files().display().to_string();
    let public = json!({"file_id": file.id, "access": "public"});
    let share: shared::ShareResponse = ada.post(paths::SHARES, public).await.ok();

    let mut answers = Vec::new();
    for path in [
        paths::AUTH_SESSION.to_string(),
        paths::AUTH_ME.into(),
        paths::AUTH_SESSIONS.into(),
        paths::FILES.into(),
        paths::file(file.id),
        paths::UPLOADS.into(),
        paths::SHARES.into(),
        paths::share_access(&share.share_token),
        paths::share_download(&share.share_token),
        paths::HEALTH.into(),
    ] {
        answers.push(ada.get(&path).await.done());
    }
    ada.delete(&paths::file(file.id)).await.done();
    answers.push(ada.get(paths::FILES_TRASH).await.done());
    std::fs::remove_dir_all(site.files().join("users")).unwrap();
    answers.push(
        ada.post(&paths::file_restore(file.id), json!({}))
            .await
            .done(),
    );
    answers.push(ada.download(file.id).await);
    for Reply { body, headers, .. } in &answers {
        let everything = format!("{headers:?} {}", String::from_utf8_lossy(body));
        for secret in [&key, &hash, &root] {
            assert!(!everything.contains(secret.as_str()), "{everything}");
        }
    }

    // The log says what was done, but contains nothing that gives access.
    let cookies = ada.cookies(paths::AUTH_REFRESH);
    let tokens: Vec<&str> = cookies
        .split("; ")
        .filter_map(|cookie| cookie.split_once('='))
        .map(|(_, token)| token)
        .collect();
    assert_eq!(tokens.len(), 2);
    let log = site.log();
    assert!(
        log.contains("/api/v1/shares/access/:token/download"),
        "{log}"
    );
    for secret in [
        tokens[0],
        tokens[1],
        &share.share_token,
        &ada.csrf(),
        &key,
        crate::support::PASSWORD,
        "Correct-Horse",
        &hash,
    ] {
        assert!(!log.contains(secret), "{secret} is in the log");
    }
    assert!(!log.contains(crate::support::JWT_SECRET));
}

async fn trash(client: &Client) -> PaginatedResponse<TrashEntry> {
    client.get(&paths::list_trash(1, 50)).await.ok()
}
