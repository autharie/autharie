use thiserror::Error;

pub mod tokens;
pub mod value_objects;

pub use tokens::ThemeTokens;
pub use value_objects::{ThemeRealm, parse_realm};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ThemeError {
    #[error("{reason}")]
    Invalid { reason: String },
}

impl ThemeError {
    pub fn invalid(reason: impl Into<String>) -> Self {
        Self::Invalid {
            reason: reason.into(),
        }
    }
}
