use std::sync::{Arc, Mutex};

use autharie_auth::Identity;
use autharie_domain::CoreError;
use autharie_domain::agents::registry::SealingJwk;
use autharie_domain::audit::ports::AuditRepository;
use autharie_domain::audit::{AuditBatch, AuditCursor, AuditEntry};
use autharie_domain::deployments::DeploymentId;
use autharie_domain::iam::entities::IamInput;
use autharie_domain::iam::ports::{IamPolicy, IamRepository};
use autharie_domain::iam::{Envelope, IamAccess, IamOperation, IamRequest, IamState, IamVerdict};
use autharie_domain::organisation::OrganisationId;
use autharie_domain::user::ports::UserRepository;
use autharie_domain::user::{User, UserId};
use autharie_domain::webhooks::ports::KnownRealms;
use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

const FIXTURE: &str =
    include_str!("../../../autharie-operator-core/tests/fixtures/iam-envelope.json");

pub fn sealing_key() -> SealingJwk {
    let fixture: Value = serde_json::from_str(FIXTURE).expect("the committed fixture is JSON");
    let private = &fixture["private_jwk"];

    serde_json::from_value(serde_json::json!({
        "kty": "RSA", "n": private["n"], "e": private["e"], "alg": "RSA-OAEP-256"
    }))
    .expect("a public sealing key")
}

pub fn realms_create_input(
    realm: &str,
    name: &str,
    display_name: Option<&str>,
) -> Result<IamInput, CoreError> {
    IamInput::parse(
        realm,
        IamOperation::realms_create(name, display_name)?,
        sealing_key(),
    )
}

#[derive(Debug, Clone, Default)]
pub struct OpenedRequests(Arc<Mutex<Vec<IamRequest>>>);

impl OpenedRequests {
    pub fn all(&self) -> Vec<IamRequest> {
        self.0.lock().expect("not poisoned").clone()
    }
}

impl IamRepository for OpenedRequests {
    async fn open(&self, request: &IamRequest, _: usize) -> Result<bool, CoreError> {
        self.0.lock().expect("not poisoned").push(request.clone());
        Ok(true)
    }

    async fn get(
        &self,
        _: DeploymentId,
        _: Uuid,
        _: DateTime<Utc>,
    ) -> Result<Option<IamRequest>, CoreError> {
        Ok(None)
    }

    async fn record_outcome(
        &self,
        _: DeploymentId,
        _: Uuid,
        _: &IamVerdict,
        _: DateTime<Utc>,
    ) -> Result<bool, CoreError> {
        Ok(false)
    }

    async fn take_envelope(
        &self,
        _: DeploymentId,
        _: Uuid,
        _: DateTime<Utc>,
    ) -> Result<Option<Envelope>, CoreError> {
        Ok(None)
    }

    async fn purge_expired(&self, _: DateTime<Utc>) -> Result<u64, CoreError> {
        Ok(0)
    }
}

#[derive(Debug, Clone)]
pub struct RealmsOf(pub Vec<String>);

impl KnownRealms for RealmsOf {
    async fn known_realms(&self, _: DeploymentId) -> Result<Vec<String>, CoreError> {
        Ok(self.0.clone())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct OneUser;

impl UserRepository for OneUser {
    async fn upsert_by_email(&self, user: &User) -> Result<User, CoreError> {
        Ok(user.clone())
    }

    async fn find_by_sub(&self, sub: &str) -> Result<Option<User>, CoreError> {
        let at = Utc::now();

        Ok(Some(User {
            id: UserId(Uuid::from_u128(4)),
            email: "member@example.com".to_string(),
            name: "member".to_string(),
            sub: sub.to_string(),
            created_at: at,
            updated_at: at,
        }))
    }

    async fn find_by_email(&self, _: &str) -> Result<Option<User>, CoreError> {
        Ok(None)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Trail(Arc<Mutex<Vec<AuditEntry>>>);

impl Trail {
    pub fn all(&self) -> Vec<AuditEntry> {
        self.0.lock().expect("not poisoned").clone()
    }
}

impl AuditRepository for Trail {
    async fn append(&self, entry: AuditEntry) -> Result<(), CoreError> {
        self.0.lock().expect("not poisoned").push(entry);
        Ok(())
    }

    async fn list_for_organisation(
        &self,
        _: OrganisationId,
        _: Option<AuditCursor>,
        _: usize,
    ) -> Result<AuditBatch, CoreError> {
        Ok(AuditBatch {
            entries: self.all(),
            next_cursor: None,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct IamRights {
    may_manage: bool,
}

impl IamRights {
    pub fn to_manage() -> Self {
        Self { may_manage: true }
    }

    pub fn to_view_only() -> Self {
        Self { may_manage: false }
    }
}

impl IamPolicy for IamRights {
    async fn can_access_iam(
        &self,
        _: Identity,
        _: OrganisationId,
        access: IamAccess,
    ) -> Result<(), CoreError> {
        if self.may_manage || access == IamAccess::Read {
            return Ok(());
        }
        Err(CoreError::PermissionDenied {
            reason: "insufficient permissions".to_string(),
        })
    }
}

pub fn is_pending(request: &IamRequest) -> bool {
    request.state == IamState::Pending
}
