use chrono::{DateTime, Utc};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpRestoreRequest {
    pub id: String,
    pub key: String,
    pub requested_at: DateTime<Utc>,
}
