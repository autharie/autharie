use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApiToken {
    pub id: Uuid,
    pub organisation_id: Uuid,
    pub role_id: Uuid,
    pub creator_user_id: Uuid,
    pub name: String,
    subject: String,
}

impl ApiToken {
    pub fn new(
        id: Uuid,
        organisation_id: Uuid,
        role_id: Uuid,
        creator_user_id: Uuid,
        name: String,
    ) -> Self {
        Self {
            id,
            organisation_id,
            role_id,
            creator_user_id,
            name,
            subject: format!("api-token:{id}"),
        }
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }
}
