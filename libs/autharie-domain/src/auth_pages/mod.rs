pub mod document;
pub mod ports;
pub mod service;

use std::fmt;

use chrono::{DateTime, Utc};
use serde::Serialize;
use thiserror::Error;
use utoipa::ToSchema;

pub use document::{
    BLOCK_TYPES, MAX_BODY_BYTES, MAX_DEPTH, MAX_NODES, PROP_KEYS, PageDocument, PageSave,
};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AuthPageError {
    #[error("{reason}")]
    Invalid { reason: String },

    #[error("the page was saved by someone else: reload it before saving again")]
    VersionConflict,
}

impl AuthPageError {
    pub fn invalid(reason: impl Into<String>) -> Self {
        Self::Invalid {
            reason: reason.into(),
        }
    }
}

pub const PAGE_TYPES: [PageType; 14] = [
    PageType::Login,
    PageType::Register,
    PageType::Totp,
    PageType::ForgotPassword,
    PageType::ResetPassword,
    PageType::MagicLinkRequest,
    PageType::MagicLinkVerify,
    PageType::VerifyEmail,
    PageType::EmailVerified,
    PageType::TotpSetup,
    PageType::DeviceVerify,
    PageType::DeviceVerified,
    PageType::Consent,
    PageType::AccountChooser,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PageType {
    Login,
    Register,
    Totp,
    ForgotPassword,
    ResetPassword,
    MagicLinkRequest,
    MagicLinkVerify,
    VerifyEmail,
    EmailVerified,
    TotpSetup,
    DeviceVerify,
    DeviceVerified,
    Consent,
    AccountChooser,
}

impl PageType {
    pub fn parse(value: &str) -> Result<Self, AuthPageError> {
        PAGE_TYPES
            .into_iter()
            .find(|page_type| page_type.as_str() == value)
            .ok_or_else(|| {
                AuthPageError::invalid(format!(
                    "page_type '{}' is not a known page type",
                    document::shown(value)
                ))
            })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Register => "register",
            Self::Totp => "totp",
            Self::ForgotPassword => "forgot_password",
            Self::ResetPassword => "reset_password",
            Self::MagicLinkRequest => "magic_link_request",
            Self::MagicLinkVerify => "magic_link_verify",
            Self::VerifyEmail => "verify_email",
            Self::EmailVerified => "email_verified",
            Self::TotpSetup => "totp_setup",
            Self::DeviceVerify => "device_verify",
            Self::DeviceVerified => "device_verified",
            Self::Consent => "consent",
            Self::AccountChooser => "account_chooser",
        }
    }
}

impl fmt::Display for PageType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, ToSchema)]
#[serde(transparent)]
#[schema(value_type = i64)]
pub struct PageVersion(i64);

impl PageVersion {
    pub fn new(value: i64) -> Result<Self, AuthPageError> {
        if value < 1 {
            return Err(AuthPageError::invalid("version is not a positive integer"));
        }

        Ok(Self(value))
    }

    pub fn from_stored(value: i64) -> Self {
        Self(value)
    }

    pub fn get(self) -> i64 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct AuthPage {
    pub page_type: PageType,
    #[schema(value_type = Object)]
    pub document: serde_json::Value,
    pub version: PageVersion,
    pub updated_at: DateTime<Utc>,
}

#[cfg(test)]
mod tests;
