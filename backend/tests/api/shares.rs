//! Public links and files shared with one person.

use chrono::{Duration, Utc};
use reqwest::Method;
use serde_json::{json, Value};
use shared::{
    paths, FileEntry, ReceivedShareResponse, ShareAccess, ShareResponse, SharedFileResponse,
};

use crate::support::{email, sample, sha256, Client, Reply, Site, PASSWORD};

#[tokio::test]
async fn anyone_can_download_through_a_public_link_until_it_is_revoked() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let content = sample(2_500_000, 1);
    let file = ada.upload("holiday.mp4", None, &content).await;
    let share = create(&ada, json!({"file_id": file.id, "access": "public"})).await;
    assert_eq!(
        (share.access, share.recipient_email.as_deref()),
        (ShareAccess::Public, None)
    );
    assert!(share.share_token.len() >= 40, "{}", share.share_token);
    assert_eq!(ada.list(None).await.page.items[0].active_share_count, 1);

    let visitor = site.visitor();
    let open: SharedFileResponse = visitor
        .get(&paths::share_access(&share.share_token))
        .await
        .ok();
    assert_eq!(
        (open.file_name.as_str(), open.size_bytes),
        ("holiday.mp4", 2_500_000)
    );
    assert_eq!(
        (open.owner_username.as_str(), open.checksum),
        ("ada", Some(sha256(&content)))
    );
    let download = visitor
        .get(&paths::share_download(&share.share_token))
        .await
        .done();
    assert_eq!(sha256(&download.body), sha256(&content));
    assert!(download
        .header("content-disposition")
        .contains("holiday.mp4"));
    let request = visitor.request(Method::GET, &paths::share_download(&share.share_token));
    let part = Reply::to(request.header("range", "bytes=10-19")).await;
    assert_eq!((part.status, part.body.as_slice()), (206, &content[10..20]));

    // It is a link to one file and nothing else, and only for reading.
    visitor
        .download(file.id)
        .await
        .fails(401, "UNAUTHENTICATED");
    for method in [Method::DELETE, Method::PATCH, Method::POST] {
        let reply = visitor
            .send(method, &paths::share_access(&share.share_token), None)
            .await;
        reply.fails(405, "METHOD_NOT_ALLOWED");
    }
    for token in ["wrong", &share.share_token[1..], "%00", "..%2F..%2Fetc"] {
        visitor
            .get(&paths::share_access(token))
            .await
            .fails(404, "SHARE_NOT_FOUND");
    }

    ada.delete(&paths::share(share.id)).await.done();
    visitor
        .get(&paths::share_access(&share.share_token))
        .await
        .fails(404, "SHARE_NOT_FOUND");
    visitor
        .get(&paths::share_download(&share.share_token))
        .await
        .fails(404, "SHARE_NOT_FOUND");
    ada.delete(&paths::share(share.id))
        .await
        .fails(404, "SHARE_NOT_FOUND");
    assert!(list(&ada, None).await.is_empty());
    assert_eq!(ada.list(None).await.page.items[0].active_share_count, 0);
}

#[tokio::test]
async fn only_the_recipient_can_open_a_private_share() {
    let site = Site::started(&[]).await;
    let (ada, grace) = (site.register("ada").await, site.register("grace").await);
    let (alan, visitor) = (site.register("alan").await, site.visitor());
    let content = sample(3000, 2);
    let file = ada.upload("contract.pdf", None, &content).await;
    let body =
        json!({"file_id": file.id, "access": "recipient", "recipient_email": "GRACE@example.com"});
    let share = create(&ada, body.clone()).await;
    assert_eq!(share.recipient_email.as_deref(), Some("grace@example.com"));

    for path in [
        paths::share_access(&share.share_token),
        paths::share_download(&share.share_token),
    ] {
        visitor.get(&path).await.fails(401, "SHARE_LOGIN_REQUIRED");
        let error = alan.get(&path).await.fails(403, "SHARE_WRONG_RECIPIENT");
        assert!(!error.message.contains("grace") && !error.message.contains("contract"));
        grace.get(&path).await.done();
        // The owner can check what the recipient sees.
        ada.get(&path).await.done();
    }
    let download = grace.get(&paths::share_download(&share.share_token)).await;
    assert_eq!(download.body, content);
    // Knowing the ID of the file is not enough, even for the recipient.
    grace.download(file.id).await.fails(404, "NOT_FOUND");

    let received = received(&grace).await;
    assert_eq!(received.len(), 1);
    assert_eq!(
        (received[0].file_name.as_str(), received[0].size_bytes),
        ("contract.pdf", 3000)
    );
    assert_eq!(received[0].share_token, share.share_token);
    assert!(self::received(&alan).await.is_empty());

    // Whoever has the address later is somebody else. The share belongs to the account.
    site.sql("UPDATE users SET email = 'hopper@example.com' WHERE username = 'grace'")
        .await;
    site.sql("UPDATE users SET email = 'grace@example.com' WHERE username = 'alan'")
        .await;
    alan.get(&paths::share_download(&share.share_token))
        .await
        .fails(403, "SHARE_WRONG_RECIPIENT");
    grace
        .get(&paths::share_download(&share.share_token))
        .await
        .done();

    // Others cannot revoke it. The owner can, and the recipient is out at once.
    for client in [&grace, &alan] {
        client
            .delete(&paths::share(share.id))
            .await
            .fails(404, "SHARE_NOT_FOUND");
    }
    ada.delete(&paths::share(share.id)).await.done();
    grace
        .get(&paths::share_download(&share.share_token))
        .await
        .fails(404, "SHARE_NOT_FOUND");
    assert!(self::received(&grace).await.is_empty());

    // An account that was deactivated neither shares nor receives.
    site.sql("UPDATE users SET email = 'alan@example.com' WHERE username = 'alan'")
        .await;
    let body = json!({"file_id": file.id, "access": "recipient", "recipient_email": email("alan")});
    let share = create(&ada, body).await;
    site.sql("UPDATE users SET is_active = false WHERE username = 'alan'")
        .await;
    alan.get(&paths::share_access(&share.share_token))
        .await
        .fails(401, "SHARE_LOGIN_REQUIRED");
    site.sql("UPDATE users SET is_active = true WHERE username = 'alan'")
        .await;
    alan.get(&paths::share_access(&share.share_token))
        .await
        .done();
    site.sql("UPDATE users SET is_active = false WHERE username = 'ada'")
        .await;
    alan.get(&paths::share_access(&share.share_token))
        .await
        .fails(404, "SHARE_NOT_FOUND");
    assert!(self::received(&alan).await.is_empty());
}

#[tokio::test]
async fn shares_expire() {
    let site = Site::started(&[]).await;
    let (ada, grace) = (site.register("ada").await, site.register("grace").await);
    let file = ada.upload("a.txt", None, b"content").await;
    let expires_at = Utc::now() + Duration::hours(1);
    let public = json!({"file_id": file.id, "access": "public", "expires_at": expires_at});
    let public = create(&ada, public).await;
    let private = json!({"file_id": file.id, "access": "recipient", "recipient_email": email("grace"), "expires_at": expires_at});
    let private_share = create(&ada, private.clone()).await;
    assert!(!public.is_expired);
    assert_eq!(
        public.expires_at.unwrap().timestamp(),
        expires_at.timestamp()
    );
    let visitor = site.visitor();
    visitor
        .get(&paths::share_download(&public.share_token))
        .await
        .done();
    grace
        .get(&paths::share_download(&private_share.share_token))
        .await
        .done();

    site.sql("UPDATE shares SET expires_at = NOW()").await;
    visitor
        .get(&paths::share_download(&public.share_token))
        .await
        .fails(410, "SHARE_EXPIRED");
    visitor
        .get(&paths::share_access(&public.share_token))
        .await
        .fails(410, "SHARE_EXPIRED");
    grace
        .get(&paths::share_download(&private_share.share_token))
        .await
        .fails(410, "SHARE_EXPIRED");
    // Outsiders still only learn that they have to sign in.
    visitor
        .get(&paths::share_access(&private_share.share_token))
        .await
        .fails(401, "SHARE_LOGIN_REQUIRED");
    assert!(received(&grace).await.is_empty());
    assert_eq!(ada.list(None).await.page.items[0].active_share_count, 0);
    // The owner sees why the links stopped working, and can share again.
    let shares = list(&ada, Some(file.id)).await;
    assert_eq!(shares.len(), 2);
    assert!(shares.iter().all(|share| share.is_expired));
    create(&ada, private).await;
}

#[tokio::test]
async fn deleting_a_file_ends_its_shares_for_good() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let folder = ada.folder("Folder", None).await;
    let file = ada.upload("a.txt", Some(folder.id), b"content").await;
    let share = create(&ada, json!({"file_id": file.id, "access": "public"})).await;
    let visitor = site.visitor();

    // Renaming and moving keep the link, which shows the current name.
    ada.patch(
        &paths::file(file.id),
        json!({"name": "b.txt", "parent_id": null}),
    )
    .await
    .done();
    let open: SharedFileResponse = visitor
        .get(&paths::share_access(&share.share_token))
        .await
        .ok();
    assert_eq!(open.file_name, "b.txt");
    ada.patch(&paths::file(file.id), json!({"parent_id": folder.id}))
        .await
        .done();

    ada.delete(&paths::file(folder.id)).await.done();
    visitor
        .get(&paths::share_download(&share.share_token))
        .await
        .fails(404, "SHARE_NOT_FOUND");
    assert!(list(&ada, None).await.is_empty());
    // Bringing the file back must not silently publish it again.
    ada.post(&paths::file_restore(folder.id), json!({}))
        .await
        .ok::<FileEntry>();
    ada.download(file.id).await.done();
    visitor
        .get(&paths::share_download(&share.share_token))
        .await
        .fails(404, "SHARE_NOT_FOUND");

    ada.delete(&paths::file(folder.id)).await.done();
    ada.delete(paths::FILES_TRASH).await.done();
    visitor
        .get(&paths::share_download(&share.share_token))
        .await
        .fails(404, "SHARE_NOT_FOUND");
}

#[tokio::test]
async fn impossible_shares_are_refused() {
    let site = Site::started(&[]).await;
    let (ada, grace) = (site.register("ada").await, site.register("grace").await);
    let file = ada.upload("a.txt", None, b"content").await;
    let folder = ada.folder("Folder", None).await;
    let past = Utc::now() - Duration::minutes(1);
    for (body, field) in [
        (json!({"access": "recipient"}), "recipient_email"),
        (
            json!({"access": "recipient", "recipient_email": "nope"}),
            "recipient_email",
        ),
        (
            json!({"access": "recipient", "recipient_email": email("nobody")}),
            "recipient_email",
        ),
        (
            json!({"access": "recipient", "recipient_email": email("ada")}),
            "recipient_email",
        ),
        (
            json!({"access": "public", "recipient_email": email("grace")}),
            "recipient_email",
        ),
        (
            json!({"access": "public", "expires_at": past}),
            "expires_at",
        ),
        (json!({"access": "public", "file_id": folder.id}), "file_id"),
    ] {
        let mut request = json!({"file_id": file.id});
        request
            .as_object_mut()
            .unwrap()
            .extend(body.as_object().unwrap().clone());
        let error = ada
            .post(paths::SHARES, request)
            .await
            .fails(422, "VALIDATION_ERROR");
        assert!(error.details.unwrap().get(field).is_some(), "{body}");
    }
    // Sharing is read-only, and the kind of access has to be chosen.
    for body in [
        json!({"file_id": file.id, "access": "public", "permissions": "write"}),
        json!({"file_id": file.id, "access": "public", "permissions": "edit"}),
        json!({"file_id": file.id, "access": "everybody"}),
        json!({"file_id": file.id}),
    ] {
        ada.post(paths::SHARES, body)
            .await
            .fails(422, "VALIDATION_ERROR");
    }
    assert!(list(&ada, None).await.is_empty());

    let body =
        json!({"file_id": file.id, "access": "recipient", "recipient_email": email("grace")});
    create(&ada, body.clone()).await;
    ada.post(paths::SHARES, body).await.fails(409, "CONFLICT");
    grace
        .post(
            paths::SHARES,
            json!({"file_id": file.id, "access": "public"}),
        )
        .await
        .fails(404, "NOT_FOUND");
}

#[tokio::test]
async fn sharing_does_not_help_to_find_out_who_has_an_account() {
    let site = Site::started(&[("AR3MIS_AUTH_RATE_LIMIT_ATTEMPTS", "5")]).await;
    let ada = site.register("ada").await;
    let file = ada.upload("a.txt", None, b"content").await;
    let ask = |name: &str| {
        let body =
            json!({"file_id": file.id, "access": "recipient", "recipient_email": email(name)});
        ada.post(paths::SHARES, body)
    };
    for index in 0..5 {
        ask(&format!("guess{index}"))
            .await
            .fails(422, "VALIDATION_ERROR");
    }
    ask("guess6").await.fails(429, "RATE_LIMITED");
    // Public links are not affected.
    create(&ada, json!({"file_id": file.id, "access": "public"})).await;
    ada.sign_in("ada", PASSWORD).await.done();
}

async fn create(client: &Client, body: Value) -> ShareResponse {
    client.post(paths::SHARES, body).await.ok()
}

async fn list(client: &Client, file_id: Option<i64>) -> Vec<ShareResponse> {
    client.get(&paths::list_shares(file_id)).await.ok()
}

async fn received(client: &Client) -> Vec<ReceivedShareResponse> {
    client.get(paths::SHARES_RECEIVED).await.ok()
}
