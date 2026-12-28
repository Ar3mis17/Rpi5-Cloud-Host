//! Who is signed in. The one place in the app that knows.
//!
//! The tokens themselves are in cookies that scripts cannot read. What is kept here is
//! gone when the page is closed, and [`crate::api::Api::load_session`] asks the server for
//! it when the page is opened again.

use leptos::prelude::*;
use shared::{AuthResponse, ServerFeatures, SessionInfo, UserResponse};

use crate::{api::ApiError, device};

#[derive(Debug, Clone, PartialEq)]
pub enum SessionState {
    /// The server has not answered yet. Neither redirect nor load anything private.
    Loading,
    /// The server could not be asked. That does not mean that the user is signed out.
    Unknown(ApiError),
    SignedOut,
    SignedIn(UserResponse),
}

#[derive(Clone, Copy)]
pub struct Session {
    state: RwSignal<SessionState>,
    features: RwSignal<Option<ServerFeatures>>,
    notice: RwSignal<Option<String>>,
    csrf_token: StoredValue<Option<String>>,
    has_left: StoredValue<bool>,
}

impl Session {
    pub fn new() -> Self {
        Self {
            state: RwSignal::new(SessionState::Loading),
            features: RwSignal::new(None),
            notice: RwSignal::new(None),
            csrf_token: StoredValue::new(None),
            has_left: StoredValue::new(false),
        }
    }

    pub fn state(self) -> SessionState {
        self.state.get()
    }

    pub fn user(self) -> Option<UserResponse> {
        self.state.with(|state| match state {
            SessionState::SignedIn(user) => Some(user.clone()),
            _ => None,
        })
    }

    pub fn user_id_now(self) -> Option<i64> {
        self.state.with_untracked(|state| match state {
            SessionState::SignedIn(user) => Some(user.id),
            _ => None,
        })
    }

    pub fn is_signed_in_now(self) -> bool {
        self.user_id_now().is_some()
    }

    /// What this server allows. Unknown until it has answered once.
    pub fn features(self) -> Option<ServerFeatures> {
        self.features.get()
    }

    /// Why the user has to sign in, if there is something to explain.
    pub fn notice(self) -> Option<String> {
        self.notice.get()
    }

    pub fn csrf_token(self) -> Option<String> {
        self.csrf_token.get_value()
    }

    /// Takes over what the server says. Returns whether a refresh would sign the user in.
    pub fn update(self, info: SessionInfo) -> bool {
        self.csrf_token.set_value(info.csrf_token);
        set_if_changed(self.features, Some(info.features));
        match info.user {
            Some(user) => self.set_user(user),
            None if info.refreshable => return true,
            None => set_if_changed(self.state, SessionState::SignedOut),
        }
        false
    }

    pub fn signed_in(self, response: AuthResponse) {
        self.csrf_token.set_value(Some(response.csrf_token));
        self.set_user(response.user);
    }

    pub fn set_user(self, user: UserResponse) {
        if self.user_id_now().is_some_and(|current| current != user.id) {
            // Somebody else has signed in in another tab. Start again from the beginning,
            // so that nothing of the previous user can stay on the page.
            self.state.set(SessionState::Loading);
            device::reload();
            return;
        }
        self.notice.set(None);
        self.has_left.set_value(false);
        set_if_changed(self.state, SessionState::SignedIn(user));
    }

    /// Whoever is signed in or out stays that way until the server says otherwise.
    pub fn unknown(self, error: ApiError) {
        let is_known = self.state.with_untracked(|state| {
            matches!(state, SessionState::SignedIn(_) | SessionState::SignedOut)
        });
        if !is_known {
            self.state.set(SessionState::Unknown(error));
        }
    }

    /// The user signed out, as opposed to having to sign in again.
    pub fn left(self) {
        self.has_left.set_value(true);
        self.signed_out();
    }

    pub fn has_left(self) -> bool {
        self.has_left.get_value()
    }

    pub fn signed_out(self) {
        self.csrf_token.set_value(None);
        set_if_changed(self.state, SessionState::SignedOut);
    }

    /// The session was revoked or has expired. Everything private disappears with the
    /// pages that show it.
    pub fn ended(self) {
        if self.is_signed_in_now() {
            self.notice.set(Some(
                "Your session has ended. Sign in again to continue.".into(),
            ));
            device::announce_session_change();
        }
        self.signed_out();
    }

    pub fn set_notice(self, notice: &str) {
        self.notice.set(Some(notice.into()));
    }
}

/// Pages are rebuilt when one of these changes, and a form that is rebuilt is empty again. The
/// server is also asked while somebody is typing, for example when another tab signs out.
fn set_if_changed<T: PartialEq + Send + Sync + 'static>(signal: RwSignal<T>, next: T) {
    if signal.with_untracked(|current| *current != next) {
        signal.set(next);
    }
}
