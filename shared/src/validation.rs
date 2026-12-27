//! Input rules. The browser runs them for immediate feedback and the API runs the
//! same code again before touching the database.

use std::collections::BTreeMap;
use std::fmt;

pub const USERNAME_MIN_CHARS: usize = 3;
pub const USERNAME_MAX_CHARS: usize = 50;
pub const EMAIL_MAX_CHARS: usize = 254;
pub const PASSWORD_MIN_CHARS: usize = 12;
pub const PASSWORD_MAX_CHARS: usize = 128;
pub const ITEM_NAME_MAX_CHARS: usize = 255;

/// Problems found in a request, keyed by field name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ValidationErrors(BTreeMap<String, String>);

impl ValidationErrors {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the first problem of a field and keeps `Ok` results out.
    pub fn check(&mut self, field: &str, result: Result<(), String>) {
        if let Err(message) = result {
            self.0.entry(field.to_string()).or_insert(message);
        }
    }

    pub fn get(&self, field: &str) -> Option<&str> {
        self.0.get(field).map(String::as_str)
    }

    pub fn fields(&self) -> &BTreeMap<String, String> {
        &self.0
    }

    pub fn into_result(self) -> Result<(), Self> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(self)
        }
    }
}

impl fmt::Display for ValidationErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, message) in self.0.values().enumerate() {
            if index > 0 {
                f.write_str(" ")?;
            }
            f.write_str(message)?;
        }
        Ok(())
    }
}

impl std::error::Error for ValidationErrors {}

pub trait Validate {
    fn validate(&self) -> Result<(), ValidationErrors>;
}

/// Emails identify accounts regardless of letter case or surrounding spaces.
pub fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

pub fn check_username(username: &str) -> Result<(), String> {
    let length = username.chars().count();
    if !(USERNAME_MIN_CHARS..=USERNAME_MAX_CHARS).contains(&length) {
        return Err(format!(
            "Username must be {USERNAME_MIN_CHARS} to {USERNAME_MAX_CHARS} characters long."
        ));
    }
    if !username
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(
            "Username can only contain letters, numbers, dots, underscores and hyphens.".into(),
        );
    }
    Ok(())
}

/// Rejects what cannot be a mailbox without trying to implement RFC 5322.
pub fn check_email(email: &str) -> Result<(), String> {
    const MESSAGE: &str = "Enter a valid email address.";
    let email = email.trim();
    if email.is_empty() {
        return Err("Enter an email address.".into());
    }
    if email.chars().count() > EMAIL_MAX_CHARS {
        return Err(MESSAGE.into());
    }
    let Some((local, domain)) = email.rsplit_once('@') else {
        return Err(MESSAGE.into());
    };
    let local_ok = !local.is_empty()
        && local.len() <= 64
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && local
            .chars()
            .all(|c| c.is_alphanumeric() || "!#$%&'*+-/=?^_`{|}~.".contains(c));
    let domain_ok = domain.contains('.')
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_alphanumeric() || c == '-')
        });
    if local_ok && domain_ok {
        Ok(())
    } else {
        Err(MESSAGE.into())
    }
}

/// Length only, as NIST SP 800-63B recommends: composition rules push people
/// towards predictable passwords.
pub fn check_new_password(password: &str) -> Result<(), String> {
    let length = password.chars().count();
    if length < PASSWORD_MIN_CHARS {
        return Err(format!(
            "Password must be at least {PASSWORD_MIN_CHARS} characters long."
        ));
    }
    if length > PASSWORD_MAX_CHARS {
        return Err(format!(
            "Password must be at most {PASSWORD_MAX_CHARS} characters long."
        ));
    }
    if password.trim().is_empty() {
        return Err("Password cannot be only spaces.".into());
    }
    Ok(())
}

/// For passwords that already exist: only refuses input that cannot be right and
/// would be expensive to hash.
pub fn check_existing_password(password: &str) -> Result<(), String> {
    if password.is_empty() {
        return Err("Enter your password.".into());
    }
    if password.chars().count() > PASSWORD_MAX_CHARS {
        return Err("Password is too long.".into());
    }
    Ok(())
}

/// Names are labels in the database and never become filesystem paths, but they
/// end up as file names on the computers that download them.
pub fn check_item_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("Enter a name.".into());
    }
    if name.chars().count() > ITEM_NAME_MAX_CHARS {
        return Err(format!(
            "Name must be at most {ITEM_NAME_MAX_CHARS} characters long."
        ));
    }
    if name == "." || name == ".." {
        return Err("This name is reserved.".into());
    }
    if name.contains(['/', '\\']) {
        return Err("Name cannot contain slashes.".into());
    }
    if name.chars().any(char::is_control) {
        return Err("Name cannot contain control characters.".into());
    }
    Ok(())
}

/// Splits `photo.tar.gz` into `photo.tar` and `.gz`. Dotfiles have no extension.
pub fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(index) if index > 0 && index + 1 < name.len() => name.split_at(index),
        _ => (name, ""),
    }
}

/// `report.pdf` and 2 give `report (2).pdf`, shortened to the length limit.
pub fn numbered_name(name: &str, number: u32) -> String {
    let (stem, extension) = split_extension(name);
    let suffix = format!(" ({number}){extension}");
    let room = ITEM_NAME_MAX_CHARS.saturating_sub(suffix.chars().count());
    let stem: String = stem.chars().take(room).collect();
    format!("{stem}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usernames() {
        for ok in ["abc", "tanishq.s", "a_b-c", "नमस्ते123"] {
            // Devanagari vowel signs are not alphanumeric, so that one is refused.
            let expected = ok.chars().all(|c| c.is_alphanumeric() || "._-".contains(c));
            assert_eq!(check_username(ok).is_ok(), expected, "{ok}");
        }
        assert!(check_username("ab").is_err());
        assert!(check_username(&"a".repeat(51)).is_err());
        assert!(check_username("with space").is_err());
        assert!(check_username("semi;colon").is_err());
    }

    #[test]
    fn emails() {
        for ok in [
            "a@b.co",
            "first.last+tag@example.com",
            "  padded@example.org ",
            "x@sub.domain.example",
        ] {
            assert!(check_email(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "plain",
            "@example.com",
            "a@",
            "a@b",
            "a b@example.com",
            "a@-x.com",
            "a..b@example.com",
            "a@b..com",
            ".a@b.com",
        ] {
            assert!(check_email(bad).is_err(), "{bad}");
        }
        assert_eq!(normalize_email("  Ana@Example.COM "), "ana@example.com");
    }

    #[test]
    fn passwords_count_characters_not_bytes() {
        assert!(check_new_password("elevenchars").is_err());
        assert!(check_new_password("twelve chars").is_ok());
        assert!(check_new_password(&"é".repeat(12)).is_ok());
        assert!(check_new_password(&"a".repeat(128)).is_ok());
        assert!(check_new_password(&"a".repeat(129)).is_err());
        assert!(check_new_password(&" ".repeat(20)).is_err());
        assert!(check_existing_password("short").is_ok());
        assert!(check_existing_password("").is_err());
    }

    #[test]
    fn item_names() {
        for ok in [
            "report.pdf",
            ".env",
            "日本語.txt",
            "a b (1).tar.gz",
            "...",
            " leading",
        ] {
            assert!(check_item_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", "   ", ".", "..", "a/b", "a\\b", "nul\0", "line\nbreak"] {
            assert!(check_item_name(bad).is_err(), "{bad:?}");
        }
        assert!(check_item_name(&"é".repeat(255)).is_ok());
        assert!(check_item_name(&"é".repeat(256)).is_err());
    }

    #[test]
    fn numbered_names_keep_extension_and_limit() {
        assert_eq!(numbered_name("report.pdf", 2), "report (2).pdf");
        assert_eq!(numbered_name("archive.tar.gz", 1), "archive.tar (1).gz");
        assert_eq!(numbered_name(".bashrc", 1), ".bashrc (1)");
        assert_eq!(numbered_name("folder", 3), "folder (3)");
        assert_eq!(numbered_name("trailing.", 1), "trailing. (1)");
        let long = numbered_name(&format!("{}.bin", "x".repeat(251)), 10);
        assert_eq!(long.chars().count(), ITEM_NAME_MAX_CHARS);
        assert!(long.ends_with(" (10).bin"));
    }

    #[test]
    fn first_problem_of_a_field_wins() {
        let mut errors = ValidationErrors::new();
        errors.check("name", Err("first".into()));
        errors.check("name", Err("second".into()));
        errors.check("other", Ok(()));
        assert_eq!(errors.get("name"), Some("first"));
        assert_eq!(errors.get("other"), None);
        assert!(errors.into_result().is_err());
        assert!(ValidationErrors::new().into_result().is_ok());
    }
}
