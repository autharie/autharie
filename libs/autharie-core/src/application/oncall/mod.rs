mod links;
pub(crate) mod paging;
mod schedule;

use autharie_auth::Identity;
use autharie_domain::oncall::{
    events::OncallEvent,
    feed::{OncallEventRepository, OncallFeedServiceImpl},
};
use autharie_macros::transactional;
use chrono::{DateTime, Duration, Utc};

use crate::{AutharieService, CoreError, policy::PlatformRightsPolicy};

const RETENTION_DAYS: i64 = 30;

impl AutharieService {
    #[transactional(oncall_event)]
    pub async fn list_oncall_events(
        &self,
        identity: Identity,
        after: i64,
        limit: usize,
    ) -> Result<Vec<OncallEvent>, CoreError> {
        OncallFeedServiceImpl::new(oncall_event_repository, PlatformRightsPolicy::new())
            .list_events(identity, after, limit)
            .await
    }

    #[transactional(oncall_event)]
    pub async fn oncall_cursor(&self, identity: Identity) -> Result<i64, CoreError> {
        OncallFeedServiceImpl::new(oncall_event_repository, PlatformRightsPolicy::new())
            .cursor(identity)
            .await
    }

    #[transactional(oncall_event)]
    pub async fn confirm_oncall_events(
        &self,
        identity: Identity,
        sequence: i64,
        now: DateTime<Utc>,
    ) -> Result<i64, CoreError> {
        OncallFeedServiceImpl::new(oncall_event_repository, PlatformRightsPolicy::new())
            .confirm(identity, sequence, now)
            .await
    }

    #[transactional(oncall_event)]
    pub async fn purge_confirmed_oncall_events(
        &self,
        now: DateTime<Utc>,
    ) -> Result<u64, CoreError> {
        oncall_event_repository
            .purge(now - Duration::days(RETENTION_DAYS))
            .await
    }
}
