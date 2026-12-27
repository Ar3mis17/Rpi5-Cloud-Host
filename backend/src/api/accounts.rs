//! Registering, signing in and out, account settings, sessions and password recovery.

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use axum_extra::extract::cookie::CookieJar;
use shared::{
    error_code, validation::normalize_email, AuthResponse, ChangePasswordRequest,
    ForgotPasswordRequest, LoginRequest, MessageResponse, RegisterRequest, ResetPasswordRequest,
    ServerFeatures, SessionInfo, SessionResponse, UpdateProfileRequest, UserResponse,
};

use crate::{
    auth_utils::{
        random_token, sha256_hex, with_session_cookies, without_session_cookies, TokenType,
        ACCESS_COOKIE, REFRESH_COOKIE,
    },
    errors::{AppError, AppResult},
    extract::{Client, Path, ValidJson},
    middleware::auth::{authenticate, verify_csrf, CurrentUser},
    models::User,
    services::{accounts, sessions, sessions::Session},
    state::AppState,
};

const RESET_VALID_MINUTES: i64 = 30;

type SignedIn = (CookieJar, Json<AuthResponse>);

/// Who is signed in, if anybody. The app asks this first whenever it is opened.
pub async fn session(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> AppResult<Json<SessionInfo>> {
    let features = ServerFeatures {
        registration_enabled: state.config.registration_enabled,
        password_reset_enabled: state.mailer.is_some(),
        upload_max_size_bytes: state.config.upload_max_size_bytes,
        trash_retention_days: state.config.trash_retention_days,
    };
    let info = match authenticate(&state, &headers).await {
        Ok(current) => SessionInfo {
            user: Some((&*current.user).into()),
            csrf_token: Some(state.tokens.csrf_token(current.session_id)),
            refreshable: false,
            features,
        },
        Err(AppError::Request { .. }) => {
            let session_id = refreshable_session(&state, &headers).await?;
            SessionInfo {
                user: None,
                csrf_token: session_id.map(|id| state.tokens.csrf_token(id)),
                refreshable: session_id.is_some(),
                features,
            }
        }
        Err(error) => return Err(error),
    };
    Ok(Json(info))
}

/// The session of the refresh cookie, if that session is still alive.
async fn refreshable_session(state: &AppState, headers: &HeaderMap) -> AppResult<Option<i64>> {
    let jar = CookieJar::from_headers(headers);
    let claims = jar
        .get(REFRESH_COOKIE)
        .and_then(|cookie| state.tokens.verify(cookie.value(), TokenType::Refresh).ok());
    let Some((session_id, user_id)) =
        claims.and_then(|claims| Some((claims.sid, claims.user_id()?)))
    else {
        return Ok(None);
    };
    Ok(sessions::active_user(&state.pool, session_id, user_id)
        .await?
        .map(|_| session_id))
}

pub async fn register(
    State(state): State<AppState>,
    client: Client,
    jar: CookieJar,
    ValidJson(request): ValidJson<RegisterRequest>,
) -> AppResult<(StatusCode, SignedIn)> {
    if !state.config.registration_enabled {
        return Err(AppError::new(
            StatusCode::FORBIDDEN,
            error_code::REGISTRATION_DISABLED,
            "Registration is closed. Ask the owner of this server for an account.",
        ));
    }
    let password_hash = state.passwords.hash(request.password).await?;

    // Account, quota and session are created together or not at all.
    let mut transaction = state.pool.begin().await?;
    let user = accounts::create(
        &mut transaction,
        &request.username,
        &request.email,
        &password_hash,
        state.config.default_quota_bytes,
    )
    .await?;
    let session =
        sessions::create(&mut transaction, &state.config, user.id, &client, false).await?;
    end_previous_session(&mut transaction, &state, &jar).await?;
    transaction.commit().await?;

    tracing::info!(user = user.id, "registered");
    Ok((
        StatusCode::CREATED,
        signed_in(&state, jar, &session, &user)?,
    ))
}

pub async fn login(
    State(state): State<AppState>,
    client: Client,
    jar: CookieJar,
    ValidJson(request): ValidJson<LoginRequest>,
) -> AppResult<SignedIn> {
    let user = accounts::find_by_email(&state.pool, &request.email).await?;
    let hash = user.as_ref().map(|user| user.password_hash.clone());
    let matches = state.passwords.verify(request.password, hash).await?;
    let Some(user) = user.filter(|_| matches) else {
        return Err(AppError::new(
            StatusCode::UNAUTHORIZED,
            error_code::INVALID_CREDENTIALS,
            "The email address or password is not correct.",
        ));
    };
    if !user.is_active {
        return Err(AppError::new(
            StatusCode::FORBIDDEN,
            error_code::ACCOUNT_INACTIVE,
            "This account has been deactivated.",
        ));
    }

    let mut transaction = state.pool.begin().await?;
    let session = sessions::create(
        &mut transaction,
        &state.config,
        user.id,
        &client,
        request.remember_me,
    )
    .await?;
    end_previous_session(&mut transaction, &state, &jar).await?;
    transaction.commit().await?;

    tracing::info!(user = user.id, session = session.id, "signed in");
    signed_in(&state, jar, &session, &user)
}

/// The new cookies replace the old ones, after which nobody could end the old session
/// except from the session list.
async fn end_previous_session(
    connection: &mut sqlx::PgConnection,
    state: &AppState,
    jar: &CookieJar,
) -> AppResult<()> {
    if let Some(session_id) = presented_session(state, jar) {
        sqlx::query!(
            "UPDATE sessions SET revoked_at = NOW() WHERE id = $1 AND revoked_at IS NULL",
            session_id
        )
        .execute(connection)
        .await?;
    }
    Ok(())
}

/// The session that either cookie belongs to. Only says that we once issued it.
fn presented_session(state: &AppState, jar: &CookieJar) -> Option<i64> {
    [
        (REFRESH_COOKIE, TokenType::Refresh),
        (ACCESS_COOKIE, TokenType::Access),
    ]
    .into_iter()
    .find_map(|(name, token_type)| state.tokens.verify(jar.get(name)?.value(), token_type).ok())
    .map(|claims| claims.sid)
}

fn signed_in(
    state: &AppState,
    jar: CookieJar,
    session: &Session,
    user: &User,
) -> AppResult<SignedIn> {
    let lifetime = state.config.access_token_lifetime;
    let access_token = state.tokens.access_token(session, lifetime)?;
    let refresh_token = state.tokens.refresh_token(session)?;
    let body = AuthResponse {
        user: user.into(),
        csrf_token: state.tokens.csrf_token(session.id),
        expires_in: lifetime.num_seconds(),
    };
    Ok((
        with_session_cookies(jar, &state.config, session, access_token, refresh_token),
        Json(body),
    ))
}

pub async fn refresh(
    State(state): State<AppState>,
    client: Client,
    jar: CookieJar,
    headers: HeaderMap,
) -> AppResult<SignedIn> {
    let token = jar
        .get(REFRESH_COOKIE)
        .ok_or_else(AppError::unauthenticated)?;
    let claims = state
        .tokens
        .verify(token.value(), TokenType::Refresh)
        .map_err(|_| AppError::session_ended())?;
    verify_csrf(&state, claims.sid, &headers)?;
    let (session, user) = sessions::refresh(&state.pool, &state.config, &claims, &client)
        .await?
        .ok_or_else(AppError::session_ended)?;
    signed_in(&state, jar, &session, &user)
}

/// Ends the session on the server, not just in this browser. Works with an expired
/// access token as well, and succeeds if there is nothing to end.
pub async fn logout(
    State(state): State<AppState>,
    jar: CookieJar,
    headers: HeaderMap,
) -> AppResult<(CookieJar, StatusCode)> {
    if let Some(session_id) = presented_session(&state, &jar) {
        verify_csrf(&state, session_id, &headers)?;
        end_previous_session(&mut *state.pool.acquire().await?, &state, &jar).await?;
        tracing::info!(session = session_id, "signed out");
    }
    Ok((without_session_cookies(jar), StatusCode::NO_CONTENT))
}

pub async fn me(current: CurrentUser) -> Json<UserResponse> {
    Json((&*current.user).into())
}

pub async fn update_profile(
    State(state): State<AppState>,
    current: CurrentUser,
    ValidJson(request): ValidJson<UpdateProfileRequest>,
) -> AppResult<Json<UserResponse>> {
    let username = request
        .username
        .unwrap_or_else(|| current.user.username.clone());
    let email = request.email.map_or_else(
        || current.user.email.clone(),
        |email| normalize_email(&email),
    );
    if email != normalize_email(&current.user.email) {
        check_password(
            &state,
            &current,
            request.current_password.unwrap_or_default(),
        )
        .await?;
    }
    let user = sqlx::query_as!(
        User,
        "UPDATE users SET username = $2, email = $3, updated_at = NOW() WHERE id = $1
         RETURNING id, username, email, password_hash, role, is_active, created_at",
        current.id(),
        username,
        email,
    )
    .fetch_one(&state.pool)
    .await
    .map_err(accounts::taken)?;
    Ok(Json((&user).into()))
}

/// Asks for the password again before something that a borrowed device should not allow.
async fn check_password(
    state: &AppState,
    current: &CurrentUser,
    password: String,
) -> AppResult<()> {
    state.limiter.check(format!("password:{}", current.id()))?;
    if state
        .passwords
        .verify(password, Some(current.user.password_hash.clone()))
        .await?
    {
        return Ok(());
    }
    Err(AppError::field(
        StatusCode::FORBIDDEN,
        error_code::INVALID_CREDENTIALS,
        "current_password",
        "The current password is not correct.",
    ))
}

/// Ends all other sessions, in case the old password was known to somebody else.
pub async fn change_password(
    State(state): State<AppState>,
    current: CurrentUser,
    ValidJson(request): ValidJson<ChangePasswordRequest>,
) -> AppResult<StatusCode> {
    check_password(&state, &current, request.current_password).await?;
    let password_hash = state.passwords.hash(request.new_password).await?;
    let mut transaction = state.pool.begin().await?;
    accounts::set_password(&mut transaction, current.id(), &password_hash).await?;
    sessions::revoke_all(&mut transaction, current.id(), Some(current.session_id)).await?;
    transaction.commit().await?;
    tracing::info!(user = current.id(), "changed the password");
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_sessions(
    State(state): State<AppState>,
    current: CurrentUser,
) -> AppResult<Json<Vec<SessionResponse>>> {
    Ok(Json(
        sessions::list(&state.pool, current.id(), current.session_id).await?,
    ))
}

pub async fn revoke_session(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(session_id): Path<i64>,
) -> AppResult<StatusCode> {
    if sessions::revoke(&state.pool, current.id(), session_id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::not_found("This session has already ended."))
    }
}

pub async fn revoke_other_sessions(
    State(state): State<AppState>,
    current: CurrentUser,
) -> AppResult<StatusCode> {
    sessions::revoke_all(
        &mut *state.pool.acquire().await?,
        current.id(),
        Some(current.session_id),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Answers the same whether or not the account exists.
pub async fn forgot_password(
    State(state): State<AppState>,
    ValidJson(request): ValidJson<ForgotPasswordRequest>,
) -> AppResult<(StatusCode, Json<MessageResponse>)> {
    let Some(mailer) = &state.mailer else {
        return Err(AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            error_code::PASSWORD_RESET_DISABLED,
            "This server cannot send email. Ask its owner to create a reset link for you.",
        ));
    };
    // Checked for every address, so that a broken mail server can be reported without
    // revealing who has an account.
    if !mailer.is_available().await {
        return Err(AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            error_code::SERVICE_UNAVAILABLE,
            "The mail server cannot be reached, so no email was sent. Try again later.",
        ));
    }
    let background = state.clone();
    tokio::spawn(async move {
        if let Err(error) = send_reset_link(&background, &request.email).await {
            tracing::error!(%error, "a password recovery email was not sent");
        }
    });
    let message =
        "If this address belongs to an account, an email with a reset link is on its way.";
    Ok((
        StatusCode::ACCEPTED,
        Json(MessageResponse {
            message: message.into(),
        }),
    ))
}

async fn send_reset_link(state: &AppState, email: &str) -> AppResult<()> {
    let Some(mailer) = &state.mailer else {
        return Ok(());
    };
    let Some(user) = accounts::find_by_email(&state.pool, email)
        .await?
        .filter(|user| user.is_active)
    else {
        return Ok(());
    };
    // Nobody needs more than this. It keeps others from filling the user's inbox.
    let recent = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!" FROM password_reset_tokens
           WHERE user_id = $1 AND created_at > NOW() - INTERVAL '1 hour'"#,
        user.id,
    )
    .fetch_one(&state.pool)
    .await?;
    if recent >= 5 {
        tracing::warn!(
            user = user.id,
            "too many password recovery emails, not sending another one"
        );
        return Ok(());
    }
    let token = create_reset_token(state, user.id).await?;
    mailer
        .send_password_reset(&user.username, &user.email, &token, RESET_VALID_MINUTES)
        .await?;
    tracing::info!(user = user.id, "sent a password recovery email");
    Ok(())
}

/// Only the hash is stored. Whoever reads the database cannot use it.
pub async fn create_reset_token(state: &AppState, user_id: i64) -> AppResult<String> {
    let token = random_token()?;
    sqlx::query!(
        "INSERT INTO password_reset_tokens (user_id, token_hash, expires_at) VALUES ($1, $2, $3)",
        user_id,
        sha256_hex(&token),
        chrono::Utc::now() + chrono::Duration::minutes(RESET_VALID_MINUTES),
    )
    .execute(&state.pool)
    .await?;
    Ok(token)
}

pub async fn reset_password(
    State(state): State<AppState>,
    ValidJson(request): ValidJson<ResetPasswordRequest>,
) -> AppResult<StatusCode> {
    let invalid = || {
        AppError::new(
            StatusCode::BAD_REQUEST,
            error_code::RESET_TOKEN_INVALID,
            "This reset link has expired or was already used. Request a new one.",
        )
    };
    let mut transaction = state.pool.begin().await?;
    // Two requests with the same link cannot both get past this statement.
    let user_id = sqlx::query_scalar!(
        "UPDATE password_reset_tokens SET used_at = NOW()
         FROM users
         WHERE token_hash = $1 AND used_at IS NULL AND expires_at > NOW()
           AND users.id = user_id AND users.is_active
         RETURNING user_id",
        sha256_hex(&request.token),
    )
    .fetch_optional(&mut *transaction)
    .await?
    .ok_or_else(invalid)?;
    let password_hash = state.passwords.hash(request.new_password).await?;
    accounts::set_password(&mut transaction, user_id, &password_hash).await?;
    sessions::revoke_all(&mut transaction, user_id, None).await?;
    transaction.commit().await?;
    tracing::info!(user = user_id, "reset the password with a recovery link");
    Ok(StatusCode::NO_CONTENT)
}
