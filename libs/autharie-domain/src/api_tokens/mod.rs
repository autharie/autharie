use std::fmt;

use autharie_permission::Permissions;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Duration, Utc};
use rand::{TryRngCore, rngs::OsRng};
use serde::Serialize;
use sha2::{Digest, Sha256};
use thiserror::Error;
use utoipa::ToSchema;
use uuid::Uuid;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{CoreError, organisation::OrganisationId, role::RoleId, user::UserId};

pub mod ports;
pub mod service;

#[cfg(test)]
mod tests;

pub const TOKEN_PREFIX: &str = "aut_";
pub const MAX_ACTIVE_TOKENS: usize = 25;
pub const MAX_NAME_CHARS: usize = 64;

const SECRET_BYTES: usize = 32;
const SECRET_CHARS: usize = 43;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ApiTokenError {
    #[error("{reason}")]
    Invalid { reason: String },

    #[error("an active API token named '{name}' already exists in this organisation")]
    NameTaken { name: String },

    #[error("an organisation holds at most {MAX_ACTIVE_TOKENS} active API tokens")]
    TokenLimit,

    #[error("API token {id} was not found in this organisation")]
    NotFound { id: Uuid },
}

impl ApiTokenError {
    pub fn invalid(reason: impl Into<String>) -> Self {
        Self::Invalid {
            reason: reason.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
pub struct ApiTokenId(pub Uuid);

#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct ApiTokenSecret(String);

impl fmt::Debug for ApiTokenSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiTokenSecret(<redacted>)")
    }
}

impl ApiTokenSecret {
    pub fn generate() -> Result<Self, CoreError> {
        let mut bytes = [0u8; SECRET_BYTES];
        OsRng.try_fill_bytes(&mut bytes).map_err(|_| {
            CoreError::InternalError("the system random source is unavailable".to_string())
        })?;

        let secret = Self(format!("{TOKEN_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes)));
        bytes.zeroize();

        Ok(secret)
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let body = raw.strip_prefix(TOKEN_PREFIX)?;

        if body.len() != SECRET_CHARS {
            return None;
        }

        let decoded = URL_SAFE_NO_PAD.decode(body).ok()?;
        if decoded.len() != SECRET_BYTES {
            return None;
        }

        Some(Self(raw.to_string()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn hash(&self) -> SecretHash {
        SecretHash(Sha256::digest(self.0.as_bytes()).into())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct SecretHash([u8; 32]);

impl fmt::Debug for SecretHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretHash(<redacted>)")
    }
}

impl SecretHash {
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        <[u8; 32]>::try_from(bytes).ok().map(Self)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenName(String);

impl TokenName {
    pub fn parse(raw: &str) -> Result<Self, ApiTokenError> {
        let name = raw.trim();
        let length = name.chars().count();

        if length == 0 {
            return Err(ApiTokenError::invalid("name must not be empty"));
        }
        if length > MAX_NAME_CHARS {
            return Err(ApiTokenError::invalid(format!(
                "name must be at most {MAX_NAME_CHARS} characters"
            )));
        }
        if name.chars().any(char::is_control) {
            return Err(ApiTokenError::invalid(
                "name must not contain control characters",
            ));
        }

        Ok(Self(name.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expiry {
    Days30,
    Days90,
    Days365,
    Never,
}

impl Expiry {
    pub fn from_days(days: Option<i64>) -> Result<Self, ApiTokenError> {
        match days {
            Some(30) => Ok(Self::Days30),
            Some(90) => Ok(Self::Days90),
            Some(365) => Ok(Self::Days365),
            None => Ok(Self::Never),
            Some(_) => Err(ApiTokenError::invalid(
                "expires_in_days must be 30, 90, 365 or null",
            )),
        }
    }

    pub fn expires_at(self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        match self {
            Self::Days30 => Some(now + Duration::days(30)),
            Self::Days90 => Some(now + Duration::days(90)),
            Self::Days365 => Some(now + Duration::days(365)),
            Self::Never => None,
        }
    }
}

pub fn creator_holds(creator: Permissions, role: Permissions) -> bool {
    creator.contains(Permissions::ADMINISTRATOR) || creator.contains(role)
}

pub fn effective_permissions(role: Permissions, creator: Permissions) -> Permissions {
    if creator.contains(Permissions::ADMINISTRATOR) {
        role
    } else {
        role & creator
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ApiTokenCreator {
    pub id: Uuid,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ApiTokenView {
    pub id: ApiTokenId,
    pub name: String,
    pub role_id: RoleId,
    pub role_name: String,
    pub created_by: ApiTokenCreator,
    pub created_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub last_used_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct NewApiToken {
    pub id: ApiTokenId,
    pub organisation_id: OrganisationId,
    pub name: TokenName,
    pub role_id: RoleId,
    pub created_by: UserId,
    pub secret_hash: SecretHash,
    pub created_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredApiToken {
    pub id: ApiTokenId,
    pub organisation_id: OrganisationId,
    pub name: String,
    pub role_id: RoleId,
    pub created_by: UserId,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
}

impl StoredApiToken {
    pub fn is_usable_at(&self, now: DateTime<Utc>) -> bool {
        self.revoked_at.is_none() && self.expires_at.is_none_or(|expires_at| expires_at > now)
    }
}

#[derive(Debug)]
pub struct CreatedApiToken {
    pub token: ApiTokenView,
    pub secret: ApiTokenSecret,
}

#[derive(Debug, Clone)]
pub struct CreateApiTokenCommand {
    pub name: String,
    pub role_id: RoleId,
    pub expires_in_days: Option<i64>,
}
