//! Accounts, sessions, protection against other websites, and password recovery.

use std::sync::{Arc, Mutex};

use backend::{auth_utils::TokenKeys, services::sessions::Session};
use chrono::{Duration, Utc};
use reqwest::Method;
use serde_json::{json, Value};
use shared::{paths, AuthResponse, SessionResponse, UserResponse};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

use crate::support::{email, eventually, Client, Reply, Site, JWT_SECRET, PASSWORD};

const NEW_PASSWORD: &str = "Another-Battery-Staple-7";

#[tokio::test]
async fn register_sign_out_and_sign_in_by_email() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let me: UserResponse = ada.get(paths::AUTH_ME).await.ok();
    assert_eq!(
        (me.username.as_str(), me.email.as_str()),
        ("ada", "ada@example.com")
    );
    assert_eq!(ada.session().await.user, Some(me.clone()));

    // Signing out ends the session itself. Keeping the cookies does not help.
    let (access, refresh) = (
        cookie(&ada, "ar3mis_access"),
        cookie(&ada, "ar3mis_refresh"),
    );
    ada.post(paths::AUTH_LOGOUT, json!({})).await.done();
    assert_eq!(ada.cookies(paths::AUTH_ME), "");
    ada.get(paths::AUTH_ME).await.fails(401, "UNAUTHENTICATED");
    ada.set_cookie("ar3mis_access", &access, "/api/v1");
    ada.set_cookie("ar3mis_refresh", &refresh, "/api/v1/auth");
    ada.get(paths::AUTH_ME).await.fails(401, "SESSION_ENDED");
    ada.post(paths::AUTH_REFRESH, json!({}))
        .await
        .fails(401, "SESSION_ENDED");
    let session = ada.session().await;
    assert!(session.user.is_none() && !session.refreshable);

    // The address identifies the account, whatever its letter case. The name does not.
    let again = site.visitor();
    let body = json!({"email": " ADA@Example.com ", "password": PASSWORD});
    let session: AuthResponse = again.post(paths::AUTH_LOGIN, body).await.ok();
    assert_eq!(session.user, me);
    let body = json!({"email": "ada", "password": PASSWORD});
    again
        .post(paths::AUTH_LOGIN, body)
        .await
        .fails(422, "VALIDATION_ERROR");
}

#[tokio::test]
async fn wrong_credentials_do_not_tell_who_has_an_account() {
    let site = Site::started(&[]).await;
    site.register("ada").await;
    let visitor = site.visitor();
    let wrong = visitor.sign_in("ada", "Wrong-Horse-9-Battery").await;
    let unknown = visitor.sign_in("nobody", "Wrong-Horse-9-Battery").await;
    assert_eq!(wrong.body, unknown.body);
    wrong.fails(401, "INVALID_CREDENTIALS");
    unknown.fails(401, "INVALID_CREDENTIALS");
    assert_eq!(visitor.cookies(paths::AUTH_REFRESH), "");
}

#[tokio::test]
async fn tokens_only_travel_in_protected_cookies() {
    let site = Site::started(&[("AR3MIS_SESSION_COOKIE_SECURE", "true")]).await;
    site.visitor()
        .post(paths::AUTH_REGISTER, registration("ada"))
        .await
        .done();
    for (remember_me, lasts) in [(false, false), (true, true)] {
        let body = json!({"email": email("ada"), "password": PASSWORD, "remember_me": remember_me});
        let reply = site.visitor().post(paths::AUTH_LOGIN, body).await.done();
        let cookies: Vec<&str> = reply
            .headers
            .get_all("set-cookie")
            .iter()
            .map(|value| value.to_str().unwrap())
            .collect();
        assert_eq!(cookies.len(), 2, "{cookies:?}");
        for (name, path) in [
            ("ar3mis_access", "/api/v1"),
            ("ar3mis_refresh", "/api/v1/auth"),
        ] {
            let cookie = cookies
                .iter()
                .find(|cookie| cookie.starts_with(name))
                .unwrap();
            let attributes: Vec<&str> = cookie.split("; ").skip(1).collect();
            for expected in [
                "HttpOnly",
                "Secure",
                "SameSite=Strict",
                &format!("Path={path}"),
            ] {
                assert!(
                    attributes.contains(&expected),
                    "{expected} is missing in {cookie}"
                );
            }
            assert_eq!(cookie.contains("Max-Age="), lasts, "{cookie}");
            let token = cookie.split(['=', ';']).nth(1).unwrap();
            assert!(!reply.text().contains(token));
        }
        assert_eq!(reply.header("cache-control"), "no-store");
    }
}

#[tokio::test]
async fn registration_is_checked_and_happens_completely_or_not_at_all() {
    let mut site = Site::started(&[]).await;
    let visitor = site.visitor();
    let body = json!({"username": "a", "email": "nope", "password": "short"});
    let error = visitor
        .post(paths::AUTH_REGISTER, body)
        .await
        .fails(422, "VALIDATION_ERROR");
    let fields: Vec<String> = error
        .details
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert_eq!(fields, ["email", "password", "username"]);
    let reply = visitor
        .post(paths::AUTH_REGISTER, json!({"username": "ada"}))
        .await;
    reply.fails(422, "VALIDATION_ERROR");

    // If the session cannot be created, there is no half account either.
    site.sql(
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql AS
             $$ BEGIN RAISE EXCEPTION 'refused by the test'; END $$;
         CREATE TRIGGER refuse BEFORE INSERT ON sessions FOR EACH ROW EXECUTE FUNCTION refuse();",
    )
    .await;
    let reply = visitor
        .post(paths::AUTH_REGISTER, registration("ada"))
        .await;
    let error = reply.fails(500, "INTERNAL_ERROR");
    assert!(!error.message.contains("refused by the test"));
    assert_eq!(site.value::<i64>("SELECT COUNT(*) FROM users").await, 0);
    assert_eq!(
        site.value::<i64>("SELECT COUNT(*) FROM user_storage").await,
        0
    );
    site.sql("DROP TRIGGER refuse ON sessions").await;

    // Of several attempts at the same moment one succeeds, and the others learn why not.
    let attempts = (0..5).map(|_| {
        let visitor = site.visitor();
        async move {
            visitor
                .post(paths::AUTH_REGISTER, registration("ada"))
                .await
        }
    });
    let mut created = 0;
    for reply in futures_util::future::join_all(attempts).await {
        if reply.status == 201 {
            created += 1;
        } else {
            reply.fails(409, "CONFLICT");
        }
    }
    assert_eq!(created, 1);
    assert_eq!(site.value::<i64>("SELECT COUNT(*) FROM users").await, 1);
    assert_eq!(
        site.value::<i64>("SELECT COUNT(*) FROM user_storage").await,
        1
    );

    for (username, address, field) in [
        ("ada", "other@example.com", "username"),
        ("other", "ADA@example.com", "email"),
    ] {
        let body = json!({"username": username, "email": address, "password": PASSWORD});
        let error = visitor
            .post(paths::AUTH_REGISTER, body)
            .await
            .fails(409, "CONFLICT");
        assert!(error.details.unwrap().get(field).is_some(), "{field}");
    }

    // A private server.
    site.set("AR3MIS_REGISTRATION_ENABLED", "false");
    site.restart();
    assert!(!visitor.session().await.features.registration_enabled);
    let reply = visitor
        .post(paths::AUTH_REGISTER, registration("grace"))
        .await;
    reply.fails(403, "REGISTRATION_DISABLED");
    visitor.sign_in("ada", PASSWORD).await.done();
}

#[tokio::test]
async fn an_expired_access_token_can_be_renewed() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    expire_access_token(&site, &ada).await;

    ada.get(paths::FILES_QUOTA)
        .await
        .fails(401, "TOKEN_EXPIRED");
    let session = ada.session().await;
    assert!(session.user.is_none() && session.refreshable);
    // Enough for a page that was just loaded to renew the session.
    ada.use_csrf(&session.csrf_token.unwrap());
    let renewed: AuthResponse = ada.post(paths::AUTH_REFRESH, json!({})).await.ok();
    assert_eq!(
        (renewed.user.username.as_str(), renewed.expires_in),
        ("ada", 15 * 60)
    );
    ada.get(paths::FILES_QUOTA).await.done();

    // Without an access cookie as well, because browsers may drop it.
    ada.set_cookie("ar3mis_access", "", "/api/v1");
    ada.post(paths::AUTH_REFRESH, json!({})).await.done();
    ada.get(paths::FILES_QUOTA).await.done();

    // Signing out works with an expired token, too.
    expire_access_token(&site, &ada).await;
    ada.post(paths::AUTH_LOGOUT, json!({})).await.done();
    let open = "SELECT COUNT(*) FROM sessions WHERE revoked_at IS NULL";
    assert_eq!(site.value::<i64>(open).await, 0);
}

#[tokio::test]
async fn refresh_tokens_are_used_once() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let first = cookie(&ada, "ar3mis_refresh");

    // Tabs that refresh at the same moment all end up with the same new token.
    let replies =
        futures_util::future::join_all((0..6).map(|_| ada.post(paths::AUTH_REFRESH, json!({}))))
            .await;
    let second = cookie(&ada, "ar3mis_refresh");
    assert_ne!(first, second);
    for reply in replies {
        let reply = reply.done();
        let sent = reply.headers.get_all("set-cookie").iter();
        let sent: Vec<_> = sent
            .filter(|value| value.to_str().unwrap().contains(&second))
            .collect();
        assert_eq!(sent.len(), 1);
    }

    // A stolen token that shows up later ends the session for everybody.
    ada.post(paths::AUTH_REFRESH, json!({})).await.done();
    let current = cookie(&ada, "ar3mis_refresh");
    ada.set_cookie("ar3mis_refresh", &first, "/api/v1/auth");
    ada.post(paths::AUTH_REFRESH, json!({}))
        .await
        .fails(401, "SESSION_ENDED");
    ada.set_cookie("ar3mis_refresh", &current, "/api/v1/auth");
    ada.post(paths::AUTH_REFRESH, json!({}))
        .await
        .fails(401, "SESSION_ENDED");
    ada.get(paths::AUTH_ME).await.fails(401, "SESSION_ENDED");

    // The one before the current token is only accepted for a moment.
    let ada = site.sign_in("ada").await;
    let first = cookie(&ada, "ar3mis_refresh");
    ada.post(paths::AUTH_REFRESH, json!({})).await.done();
    site.sql("UPDATE sessions SET rotated_at = NOW() - INTERVAL '31 seconds'")
        .await;
    ada.set_cookie("ar3mis_refresh", &first, "/api/v1/auth");
    ada.post(paths::AUTH_REFRESH, json!({}))
        .await
        .fails(401, "SESSION_ENDED");
}

#[tokio::test]
async fn every_token_has_one_purpose() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let (access, refresh) = (
        cookie(&ada, "ar3mis_access"),
        cookie(&ada, "ar3mis_refresh"),
    );

    ada.set_cookie("ar3mis_access", &refresh, "/api/v1");
    ada.get(paths::AUTH_ME).await.fails(401, "UNAUTHENTICATED");
    ada.set_cookie("ar3mis_refresh", &access, "/api/v1/auth");
    ada.post(paths::AUTH_REFRESH, json!({}))
        .await
        .fails(401, "SESSION_ENDED");

    let session = current_session(&site).await;
    let forged = TokenKeys::new("a different secret that somebody made up")
        .access_token(&session, Duration::hours(1))
        .unwrap();
    // {"alg":"none","typ":"JWT"}
    let unsigned = format!(
        "eyJhbGciOiJub25lIiwidHlwIjoiSldUIn0.{}.",
        access.split('.').nth(1).unwrap()
    );
    for token in [forged.as_str(), &unsigned, "nonsense", ""] {
        ada.set_cookie("ar3mis_access", token, "/api/v1");
        ada.get(paths::AUTH_ME).await.fails(401, "UNAUTHENTICATED");
    }

    // Neither in the address nor in another header.
    ada.set_cookie("ar3mis_access", "", "/api/v1");
    let path = format!("{}?token={access}", paths::AUTH_ME);
    ada.get(&path).await.fails(401, "UNAUTHENTICATED");
    let request = ada
        .request(Method::GET, paths::AUTH_ME)
        .bearer_auth(&access);
    Reply::to(request).await.fails(401, "UNAUTHENTICATED");

    ada.set_cookie("ar3mis_access", &access, "/api/v1");
    ada.get(paths::AUTH_ME).await.done();
}

#[tokio::test]
async fn sessions_can_be_listed_and_ended() {
    let site = Site::started(&[]).await;
    let laptop = site.register("ada").await;
    let phone = site.sign_in("ada").await;
    let tablet = site.sign_in("ada").await;
    let grace = site.register("grace").await;

    let sessions: Vec<SessionResponse> = laptop.get(paths::AUTH_SESSIONS).await.ok();
    assert_eq!(sessions.len(), 3);
    assert!(sessions[0].is_current && !sessions[1].is_current && !sessions[2].is_current);
    assert_eq!(sessions[0].device_name.as_deref(), Some("Firefox on Linux"));
    assert_eq!(sessions[0].ip_address.as_deref(), Some("127.0.0.1"));

    let phones: Vec<SessionResponse> = phone.get(paths::AUTH_SESSIONS).await.ok();
    let phone_id = phones.iter().find(|session| session.is_current).unwrap().id;
    // Not by somebody else, who does not learn that it exists either.
    grace
        .delete(&paths::auth_session(phone_id))
        .await
        .fails(404, "NOT_FOUND");
    phone.get(paths::AUTH_ME).await.done();

    laptop.delete(&paths::auth_session(phone_id)).await.done();
    phone.get(paths::AUTH_ME).await.fails(401, "SESSION_ENDED");
    phone
        .post(paths::AUTH_REFRESH, json!({}))
        .await
        .fails(401, "SESSION_ENDED");
    laptop
        .delete(&paths::auth_session(phone_id))
        .await
        .fails(404, "NOT_FOUND");

    laptop.delete(paths::AUTH_SESSIONS).await.done();
    tablet.get(paths::AUTH_ME).await.fails(401, "SESSION_ENDED");
    laptop.get(paths::AUTH_ME).await.done();
    grace.get(paths::AUTH_ME).await.done();

    // Signing in again in the same browser replaces its session.
    laptop.sign_in("ada", PASSWORD).await.done();
    let sessions: Vec<SessionResponse> = laptop.get(paths::AUTH_SESSIONS).await.ok();
    assert_eq!(sessions.len(), 1);

    site.sql("UPDATE sessions SET expires_at = NOW() - INTERVAL '1 second'")
        .await;
    laptop.get(paths::AUTH_ME).await.fails(401, "SESSION_ENDED");
    laptop
        .post(paths::AUTH_REFRESH, json!({}))
        .await
        .fails(401, "SESSION_ENDED");
}

#[tokio::test]
async fn changing_the_password_ends_all_other_sessions() {
    let site = Site::started(&[]).await;
    let laptop = site.register("ada").await;
    let phone = site.sign_in("ada").await;
    let change = |current: &str, new: &str| {
        let body = json!({"current_password": current, "new_password": new});
        laptop.post(paths::AUTH_CHANGE_PASSWORD, body)
    };

    let error = change("Wrong-Horse-9-Battery", NEW_PASSWORD)
        .await
        .fails(403, "INVALID_CREDENTIALS");
    assert!(error.details.unwrap().get("current_password").is_some());
    change(PASSWORD, PASSWORD)
        .await
        .fails(422, "VALIDATION_ERROR");
    change(PASSWORD, "too short")
        .await
        .fails(422, "VALIDATION_ERROR");
    phone.get(paths::AUTH_ME).await.done();

    change(PASSWORD, NEW_PASSWORD).await.done();
    laptop.get(paths::AUTH_ME).await.done();
    laptop.post(paths::AUTH_REFRESH, json!({})).await.done();
    phone.get(paths::AUTH_ME).await.fails(401, "SESSION_ENDED");
    phone
        .sign_in("ada", PASSWORD)
        .await
        .fails(401, "INVALID_CREDENTIALS");
    phone.sign_in("ada", NEW_PASSWORD).await.done();

    let hash: String = site.value("SELECT password_hash FROM users").await;
    assert!(hash.starts_with("$argon2id$"), "{hash}");
}

#[tokio::test]
async fn account_details_can_be_changed() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    site.register("grace").await;

    let me: UserResponse = ada
        .patch(paths::AUTH_ME, json!({"username": "countess"}))
        .await
        .ok();
    assert_eq!(
        (me.username.as_str(), me.email.as_str()),
        ("countess", "ada@example.com")
    );
    ada.patch(paths::AUTH_ME, json!({"username": "grace"}))
        .await
        .fails(409, "CONFLICT");
    ada.patch(paths::AUTH_ME, json!({"username": "no spaces"}))
        .await
        .fails(422, "VALIDATION_ERROR");

    // The address is what the account signs in with, so changing it needs the password.
    let new = "Lovelace@example.com";
    ada.patch(paths::AUTH_ME, json!({"email": new}))
        .await
        .fails(403, "INVALID_CREDENTIALS");
    let body = json!({"email": "GRACE@example.com", "current_password": PASSWORD});
    ada.patch(paths::AUTH_ME, body).await.fails(409, "CONFLICT");
    let body = json!({"email": new, "current_password": PASSWORD});
    let me: UserResponse = ada.patch(paths::AUTH_ME, body).await.ok();
    assert_eq!(me.email, "lovelace@example.com");
    site.visitor()
        .sign_in("ada", PASSWORD)
        .await
        .fails(401, "INVALID_CREDENTIALS");
    site.visitor().sign_in("lovelace", PASSWORD).await.done();

    // Nobody can give themselves a role.
    ada.patch(
        paths::AUTH_ME,
        json!({"username": "countess", "role": "admin"}),
    )
    .await
    .done();
    assert_eq!(
        site.value::<i64>("SELECT COUNT(*) FROM users WHERE role <> 'user'")
            .await,
        0
    );

    site.sql("UPDATE users SET is_active = false WHERE username = 'countess'")
        .await;
    ada.get(paths::AUTH_ME).await.fails(401, "SESSION_ENDED");
    ada.post(paths::AUTH_REFRESH, json!({}))
        .await
        .fails(401, "SESSION_ENDED");
    site.visitor()
        .sign_in("lovelace", PASSWORD)
        .await
        .fails(403, "ACCOUNT_INACTIVE");
}

#[tokio::test]
async fn other_websites_cannot_act_for_the_user() {
    let site = Site::started(&[]).await;
    let ada = site.register("ada").await;
    let folder = json!({"name": "Documents"});

    let token = ada.csrf();
    for wrong in ["", "wrong", site.sign_in("ada").await.csrf().as_str()] {
        ada.use_csrf(wrong);
        ada.post(paths::FILES_FOLDER, folder.clone())
            .await
            .fails(403, "CSRF_INVALID");
        ada.post(paths::AUTH_LOGOUT, json!({}))
            .await
            .fails(403, "CSRF_INVALID");
        ada.post(paths::AUTH_REFRESH, json!({}))
            .await
            .fails(403, "CSRF_INVALID");
        // A tab of somebody who has signed out must not show the files of the next user.
        ada.get(paths::FILES).await.fails(403, "CSRF_INVALID");
    }
    ada.use_csrf(&token);
    ada.post(paths::FILES_FOLDER, folder.clone()).await.done();

    // Signing in has no session to check. Browsers say which page a request is from.
    let login = json!({"email": email("ada"), "password": PASSWORD});
    for (header, value, allowed) in [
        ("origin", "https://evil.example", false),
        ("origin", "null", false),
        ("sec-fetch-site", "cross-site", false),
        ("sec-fetch-site", "same-origin", true),
        ("origin", &format!("http://{}", ada.address()), true),
    ] {
        let visitor = site.visitor();
        let request = visitor
            .request(Method::POST, paths::AUTH_LOGIN)
            .header(header, value);
        let reply = Reply::to(request.json(&login)).await;
        if allowed {
            reply.done();
        } else {
            reply.fails(403, "ORIGIN_NOT_ALLOWED");
        }
    }

    // A form of another website can send this without asking, so it is not accepted.
    let request = ada
        .request(Method::POST, paths::FILES_FOLDER)
        .header("content-type", "text/plain");
    Reply::to(request.body(r#"{"name":"Form"}"#))
        .await
        .fails(415, "VALIDATION_ERROR");
}

#[tokio::test]
async fn guessing_passwords_is_slowed_down() {
    let site = Site::started(&[
        ("AR3MIS_AUTH_RATE_LIMIT_ATTEMPTS", "4"),
        ("AR3MIS_AUTH_RATE_LIMIT_WINDOW_SECONDS", "3"),
    ])
    .await;
    let ada = site.register("ada").await;
    let guesser = site.visitor();
    for _ in 0..3 {
        guesser
            .sign_in("ada", "Wrong-Horse-9-Battery")
            .await
            .fails(401, "INVALID_CREDENTIALS");
    }
    let refused = guesser.sign_in("ada", PASSWORD).await;
    let wait: u64 = refused.header("retry-after").parse().unwrap();
    assert!((1..=3).contains(&wait), "{wait}");
    refused.fails(429, "RATE_LIMITED");
    for path in [
        paths::AUTH_FORGOT_PASSWORD,
        paths::AUTH_RESET_PASSWORD,
        paths::AUTH_REGISTER,
    ] {
        guesser
            .post(path, json!({}))
            .await
            .fails(429, "RATE_LIMITED");
    }
    // Who is signed in already is not affected.
    ada.get(paths::AUTH_ME).await.done();
    ada.post(paths::AUTH_REFRESH, json!({})).await.done();

    tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
    guesser.sign_in("ada", PASSWORD).await.done();

    // The same for asking for the current password in the settings.
    let body = json!({"current_password": "Wrong-Horse-9-Battery", "new_password": NEW_PASSWORD});
    for _ in 0..4 {
        let reply = ada.post(paths::AUTH_CHANGE_PASSWORD, body.clone()).await;
        reply.fails(403, "INVALID_CREDENTIALS");
    }
    ada.post(paths::AUTH_CHANGE_PASSWORD, body)
        .await
        .fails(429, "RATE_LIMITED");
}

#[tokio::test]
async fn a_forgotten_password_can_be_replaced_with_a_link() {
    let mail = MailSink::start().await;
    let port = mail.port.to_string();
    let site = Site::started(&[
        ("AR3MIS_PUBLIC_BASE_URL", "https://cloud.example.com"),
        ("AR3MIS_SMTP_HOST", "127.0.0.1"),
        ("AR3MIS_SMTP_PORT", &port),
        ("AR3MIS_SMTP_TLS", "none"),
        ("AR3MIS_SMTP_FROM", "Ar3mis Cloud <cloud@example.com>"),
    ])
    .await;
    let ada = site.register("ada").await;
    let visitor = site.visitor();
    assert!(visitor.session().await.features.password_reset_enabled);

    let unknown = visitor
        .post(
            paths::AUTH_FORGOT_PASSWORD,
            json!({"email": email("nobody")}),
        )
        .await;
    let known = visitor
        .post(
            paths::AUTH_FORGOT_PASSWORD,
            json!({"email": "Ada@Example.com"}),
        )
        .await;
    assert_eq!((unknown.status, &unknown.body), (202, &known.body));
    let first = mail.next_reset_token(0).await;
    let message = mail.messages()[0].clone();
    assert!(message.contains("To: ada@example.com"), "{message}");
    assert_eq!(mail.messages().len(), 1);

    let reset = |token: &str, password: &str| {
        let body = json!({"token": token, "new_password": password});
        visitor.post(paths::AUTH_RESET_PASSWORD, body)
    };
    reset("wrong", NEW_PASSWORD)
        .await
        .fails(400, "RESET_TOKEN_INVALID");
    reset(&first, "too short")
        .await
        .fails(422, "VALIDATION_ERROR");
    // Both at once: only one of them can win.
    let (one, two) = tokio::join!(reset(&first, NEW_PASSWORD), reset(&first, NEW_PASSWORD));
    let mut statuses = [one.status, two.status];
    statuses.sort();
    assert_eq!(statuses, [204, 400]);
    reset(&first, PASSWORD)
        .await
        .fails(400, "RESET_TOKEN_INVALID");

    ada.get(paths::AUTH_ME).await.fails(401, "SESSION_ENDED");
    visitor
        .sign_in("ada", PASSWORD)
        .await
        .fails(401, "INVALID_CREDENTIALS");
    visitor.sign_in("ada", NEW_PASSWORD).await.done();

    // A link expires, and a newer password makes it useless.
    let ask = || visitor.post(paths::AUTH_FORGOT_PASSWORD, json!({"email": email("ada")}));
    ask().await.done();
    let expired = mail.next_reset_token(1).await;
    site.sql("UPDATE password_reset_tokens SET expires_at = NOW() WHERE used_at IS NULL")
        .await;
    reset(&expired, PASSWORD)
        .await
        .fails(400, "RESET_TOKEN_INVALID");
    ask().await.done();
    let outdated = mail.next_reset_token(2).await;
    let body = json!({"current_password": NEW_PASSWORD, "new_password": PASSWORD});
    visitor.post(paths::AUTH_CHANGE_PASSWORD, body).await.done();
    reset(&outdated, NEW_PASSWORD)
        .await
        .fails(400, "RESET_TOKEN_INVALID");

    // Neither the database nor the log contains a usable link.
    let hashes: Vec<String> = sqlx::query_scalar("SELECT token_hash FROM password_reset_tokens")
        .fetch_all(&site.pool)
        .await
        .unwrap();
    for token in [&first, &expired, &outdated] {
        assert!(!hashes.contains(token) && !site.log().contains(token.as_str()));
    }

    // A server without mail says so instead of pretending.
    drop(mail);
    let error = ask().await.fails(503, "SERVICE_UNAVAILABLE");
    assert!(
        error.message.contains("no email was sent"),
        "{}",
        error.message
    );
}

#[tokio::test]
async fn password_recovery_without_a_mail_server() {
    let site = Site::started(&[("AR3MIS_PUBLIC_BASE_URL", "https://cloud.example.com")]).await;
    let visitor = site.visitor();
    site.register("ada").await;
    assert!(!visitor.session().await.features.password_reset_enabled);
    let reply = visitor
        .post(paths::AUTH_FORGOT_PASSWORD, json!({"email": email("ada")}))
        .await;
    reply.fails(503, "PASSWORD_RESET_DISABLED");

    // The owner of the server can create a link instead.
    let (success, output) = site.run(&["reset-link", "--email", "ada@example.com"]);
    assert!(success, "{output}");
    let token = reset_token(&output).unwrap();
    let body = json!({"token": token, "new_password": NEW_PASSWORD});
    visitor.post(paths::AUTH_RESET_PASSWORD, body).await.done();
    visitor.sign_in("ada", NEW_PASSWORD).await.done();
}

// Helpers ---------------------------------------------------------------------------------

fn registration(name: &str) -> Value {
    json!({"username": name, "email": email(name), "password": PASSWORD})
}

fn cookie(client: &Client, name: &str) -> String {
    let cookies = client.cookies(paths::AUTH_REFRESH);
    let value = cookies
        .split("; ")
        .find_map(|cookie| cookie.strip_prefix(&format!("{name}=")));
    value
        .unwrap_or_else(|| panic!("there is no cookie {name}"))
        .to_string()
}

async fn current_session(site: &Site) -> Session {
    let (id, user_id, refresh_generation, rotated_at, expires_at, remember_me) = sqlx::query_as(
        "SELECT id, user_id, refresh_generation, rotated_at, expires_at, remember_me FROM sessions
         WHERE revoked_at IS NULL ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&site.pool)
    .await
    .unwrap();
    Session {
        id,
        user_id,
        refresh_generation,
        rotated_at,
        expires_at,
        remember_me,
    }
}

/// Puts the client into the situation of a browser that was not used for a while.
async fn expire_access_token(site: &Site, client: &Client) {
    let session = current_session(site).await;
    assert!(session.expires_at > Utc::now());
    let token = TokenKeys::new(JWT_SECRET)
        .access_token(&session, Duration::seconds(-1))
        .unwrap();
    client.set_cookie("ar3mis_access", &token, "/api/v1");
}

fn reset_token(text: &str) -> Option<String> {
    let (_, rest) = text.split_once("https://cloud.example.com/reset-password#token=")?;
    Some(rest.split_whitespace().next()?.to_string())
}

/// Just enough of a mail server to receive what the API sends.
struct MailSink {
    port: u16,
    messages: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl MailSink {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let messages = Arc::new(Mutex::new(Vec::new()));
        let received = messages.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                // One after the other. A connection that is kept open would block the next.
                let _ = tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    Self::serve(stream, &received),
                )
                .await;
            }
        });
        Self {
            port,
            messages,
            task,
        }
    }

    async fn serve(
        stream: tokio::net::TcpStream,
        received: &Mutex<Vec<String>>,
    ) -> std::io::Result<()> {
        let (reader, mut writer) = stream.into_split();
        let mut lines = BufReader::new(reader).lines();
        writer.write_all(b"220 sink ready\r\n").await?;
        while let Some(line) = lines.next_line().await? {
            let command = line.to_ascii_uppercase();
            if command == "DATA" {
                writer.write_all(b"354 go ahead\r\n").await?;
                let mut message = String::new();
                while let Some(line) = lines.next_line().await? {
                    if line == "." {
                        break;
                    }
                    message.push_str(&line);
                    message.push('\n');
                }
                // The two parts of quoted-printable that occur in plain English text.
                let message = message.replace("=\n", "").replace("=3D", "=");
                received.lock().unwrap().push(message);
                writer.write_all(b"250 stored\r\n").await?;
            } else if command == "QUIT" {
                writer.write_all(b"221 bye\r\n").await?;
                break;
            } else {
                writer.write_all(b"250 ok\r\n").await?;
            }
        }
        Ok(())
    }

    fn messages(&self) -> Vec<String> {
        self.messages.lock().unwrap().clone()
    }

    /// The token in the message with this index, which may still be on its way.
    async fn next_reset_token(&self, index: usize) -> String {
        eventually("sending an email", async || self.messages().len() > index).await;
        let message = self.messages()[index].clone();
        reset_token(&message).unwrap_or_else(|| panic!("no link in {message}"))
    }
}

impl Drop for MailSink {
    fn drop(&mut self) {
        self.task.abort();
    }
}
