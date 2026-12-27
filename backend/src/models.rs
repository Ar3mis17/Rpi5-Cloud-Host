//! Database rows that several modules use.

use chrono::{DateTime, Utc};
use shared::{UserResponse, UserRole};

#[derive(Clone)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub password_hash: String,
    pub role: String,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
}

impl From<&User> for UserResponse {
    fn from(user: &User) -> Self {
        Self {
            id: user.id,
            username: user.username.clone(),
            email: user.email.clone(),
            role: match user.role.as_str() {
                "admin" => UserRole::Admin,
                _ => UserRole::User,
            },
            is_active: user.is_active,
            created_at: user.created_at,
        }
    }
}
