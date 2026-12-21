use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use autharie_auth::OPERATOR_ROLE;
use autharie_domain::{
    CoreError,
    oncall::links::{OperatorDirectory, OperatorSubject},
    organisation::ports::{PlatformRealm, PlatformUserId},
};
use autharie_telemetry::{Peer, TracedSend};
use reqwest::Client;
use serde::Deserialize;

use super::herald_identity::RealmAdmin;

pub enum PlatformRealmAdapter {
    FerrisKey(FerrisKeyPlatformRealm),
    Disabled,
}

impl PlatformRealmAdapter {
    pub fn from_admin(realm: Option<RealmAdmin>) -> Self {
        match realm {
            Some(realm) => Self::FerrisKey(FerrisKeyPlatformRealm::new(realm)),
            None => Self::Disabled,
        }
    }
}

impl PlatformRealm for PlatformRealmAdapter {
    async fn find_user_by_email(&self, email: &str) -> Result<Option<PlatformUserId>, CoreError> {
        match self {
            Self::FerrisKey(realm) => realm.find_user_by_email(email).await,
            Self::Disabled => Ok(Some(PlatformUserId(String::new()))),
        }
    }

    async fn create_user(&self, email: &str) -> Result<PlatformUserId, CoreError> {
        match self {
            Self::FerrisKey(realm) => realm.create_user(email).await,
            Self::Disabled => Ok(PlatformUserId(String::new())),
        }
    }

    async fn request_password_setup(&self, email: &str) -> Result<(), CoreError> {
        match self {
            Self::FerrisKey(realm) => realm.request_password_setup(email).await,
            Self::Disabled => Ok(()),
        }
    }
}

pub struct FerrisKeyPlatformRealm {
    http: Client,
    realm: RealmAdmin,
}

#[derive(Deserialize)]
struct Listed {
    data: Vec<RealmUser>,
}

#[derive(Deserialize)]
struct Created {
    data: RealmUser,
}

#[derive(Deserialize)]
struct RealmUser {
    id: String,
    email: Option<String>,
}

impl FerrisKeyPlatformRealm {
    pub fn new(realm: RealmAdmin) -> Self {
        Self {
            http: Client::new(),
            realm,
        }
    }

    fn unavailable(what: &str, detail: impl std::fmt::Display) -> CoreError {
        CoreError::IdentityProviderUnavailable {
            reason: format!("could not {what}: {detail}"),
        }
    }

    fn realm_url(&self, path: &str) -> String {
        format!("{}/realms/{}/{path}", self.realm.base_url, self.realm.realm)
    }

    async fn token(&self) -> Result<String, CoreError> {
        self.realm
            .token(&self.http)
            .await
            .map_err(|reason| CoreError::IdentityProviderUnavailable { reason })
    }
}

impl PlatformRealm for FerrisKeyPlatformRealm {
    async fn find_user_by_email(&self, email: &str) -> Result<Option<PlatformUserId>, CoreError> {
        let token = self.token().await?;

        let answer = self
            .http
            .get(self.realm_url("users"))
            .query(&[("email", email), ("limit", "100")])
            .bearer_auth(token)
            .send_traced(Peer::Internal)
            .await
            .map_err(|e| Self::unavailable("look an account up", e))?;

        if !answer.status().is_success() {
            return Err(Self::unavailable("look an account up", answer.status()));
        }

        let listed: Listed = answer
            .json()
            .await
            .map_err(|e| Self::unavailable("read the accounts found", e))?;

        Ok(listed
            .data
            .into_iter()
            .find(|user| {
                user.email
                    .as_deref()
                    .is_some_and(|found| found.eq_ignore_ascii_case(email))
            })
            .map(|user| PlatformUserId(user.id)))
    }

    async fn create_user(&self, email: &str) -> Result<PlatformUserId, CoreError> {
        let token = self.token().await?;

        let answer = self
            .http
            .post(self.realm_url("users"))
            .bearer_auth(token)
            .json(&serde_json::json!({
                "username": email,
                "email": email,
                "email_verified": false,
            }))
            .send_traced(Peer::Internal)
            .await
            .map_err(|e| Self::unavailable("create an account", e))?;

        if !answer.status().is_success() {
            return Err(Self::unavailable("create an account", answer.status()));
        }

        let created: Created = answer
            .json()
            .await
            .map_err(|e| Self::unavailable("read the account just created", e))?;

        Ok(PlatformUserId(created.data.id))
    }

    async fn request_password_setup(&self, email: &str) -> Result<(), CoreError> {
        let answer = self
            .http
            .post(self.realm_url("login-actions/forgot-password"))
            .json(&serde_json::json!({ "email": email }))
            .send_traced(Peer::Internal)
            .await
            .map_err(|e| Self::unavailable("request the set-password email", e))?;

        if !answer.status().is_success() {
            return Err(Self::unavailable(
                "request the set-password email",
                answer.status(),
            ));
        }

        Ok(())
    }
}

const OPERATOR_CACHE_TTL: Duration = Duration::from_secs(60);
const DIRECTORY_TIMEOUT: Duration = Duration::from_secs(10);

/// What the realm last said about each subject, for a minute. A person who
/// loses the operator role is refused within that minute.
#[derive(Clone, Default)]
pub struct OperatorRoleCache {
    entries: Arc<Mutex<HashMap<String, (bool, Instant)>>>,
}

impl OperatorRoleCache {
    fn get(&self, subject: &OperatorSubject, now: Instant) -> Option<bool> {
        let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let (answer, at) = entries.get(subject.as_str())?;
        (now.saturating_duration_since(*at) < OPERATOR_CACHE_TTL).then_some(*answer)
    }

    fn put(&self, subject: &OperatorSubject, answer: bool, now: Instant) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.retain(|_, (_, at)| now.saturating_duration_since(*at) < OPERATOR_CACHE_TTL);
        entries.insert(subject.as_str().to_string(), (answer, now));
    }
}

pub enum OperatorDirectoryAdapter {
    FerrisKey(FerrisKeyOperatorDirectory),
    Disabled,
}

impl OperatorDirectoryAdapter {
    pub fn from_admin(realm: Option<RealmAdmin>, cache: OperatorRoleCache) -> Self {
        match realm {
            Some(realm) => Self::FerrisKey(FerrisKeyOperatorDirectory::new(realm, cache)),
            None => Self::Disabled,
        }
    }
}

impl OperatorDirectory for OperatorDirectoryAdapter {
    async fn is_operator(&self, subject: &OperatorSubject) -> Result<bool, CoreError> {
        match self {
            Self::FerrisKey(directory) => directory.is_operator(subject).await,
            Self::Disabled => Err(CoreError::IdentityProviderUnavailable {
                reason: "no realm administrator is configured to check operators".to_string(),
            }),
        }
    }
}

pub struct FerrisKeyOperatorDirectory {
    http: Client,
    realm: RealmAdmin,
    cache: OperatorRoleCache,
}

#[derive(Deserialize)]
struct UserRoles {
    data: Vec<RealmRole>,
}

#[derive(Deserialize)]
struct RealmRole {
    name: String,
}

impl FerrisKeyOperatorDirectory {
    pub fn new(realm: RealmAdmin, cache: OperatorRoleCache) -> Self {
        Self {
            http: Client::builder()
                .timeout(DIRECTORY_TIMEOUT)
                .build()
                .unwrap_or_default(),
            realm,
            cache,
        }
    }

    fn unavailable(detail: impl std::fmt::Display) -> CoreError {
        CoreError::IdentityProviderUnavailable {
            reason: format!("could not read the roles of an account: {detail}"),
        }
    }

    async fn is_operator_at(
        &self,
        subject: &OperatorSubject,
        now: Instant,
    ) -> Result<bool, CoreError> {
        if let Some(answer) = self.cache.get(subject, now) {
            return Ok(answer);
        }

        let token = self
            .realm
            .token(&self.http)
            .await
            .map_err(|reason| CoreError::IdentityProviderUnavailable { reason })?;

        let answer = self
            .http
            .get(format!(
                "{}/realms/{}/users/{subject}/roles",
                self.realm.base_url, self.realm.realm
            ))
            .bearer_auth(token)
            .send_traced(Peer::Internal)
            .await
            .map_err(Self::unavailable)?;

        let holds = if answer.status() == reqwest::StatusCode::NOT_FOUND {
            false
        } else if answer.status().is_success() {
            answer
                .json::<UserRoles>()
                .await
                .map_err(Self::unavailable)?
                .data
                .iter()
                .any(|role| role.name == OPERATOR_ROLE)
        } else {
            return Err(Self::unavailable(answer.status()));
        };

        self.cache.put(subject, holds, now);
        Ok(holds)
    }
}

impl OperatorDirectory for FerrisKeyOperatorDirectory {
    async fn is_operator(&self, subject: &OperatorSubject) -> Result<bool, CoreError> {
        self.is_operator_at(subject, Instant::now()).await
    }
}

#[cfg(test)]
mod tests;
