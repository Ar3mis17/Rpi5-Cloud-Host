//! The contract between the API and the browser app: request and response types,
//! validation rules, error codes and URL paths. Both sides compile against this
//! crate, so a change here breaks the build of whichever side was not updated.

pub mod error_code;
pub mod paths;
mod types;
pub mod validation;

pub use types::*;
pub use validation::{Validate, ValidationErrors};
