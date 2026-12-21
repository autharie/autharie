use std::future::Future;

use chrono::{DateTime, Utc};

use crate::{CoreError, incidents::IncidentId, signals::SignalId};

use super::{AnnouncedShift, Page, PageId, PageReason};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unpaged {
    pub incidents: Vec<IncidentId>,
    pub signals: Vec<SignalId>,
}

pub trait PageRepository: Send + Sync {
    fn insert(&self, page: &Page) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn find_for_update(
        &self,
        id: PageId,
    ) -> impl Future<Output = Result<Option<Page>, CoreError>> + Send;

    fn find_open_for_update(
        &self,
        reason: PageReason,
    ) -> impl Future<Output = Result<Option<Page>, CoreError>> + Send;

    fn save(&self, page: &Page) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn unpaged(
        &self,
        since: DateTime<Utc>,
        limit: usize,
    ) -> impl Future<Output = Result<Unpaged, CoreError>> + Send;

    fn due(
        &self,
        now: DateTime<Utc>,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<PageId>, CoreError>> + Send;

    fn settled(&self, limit: usize) -> impl Future<Output = Result<Vec<PageId>, CoreError>> + Send;

    fn quiet_sev3(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<IncidentId>, CoreError>> + Send;

    fn last_handover(
        &self,
    ) -> impl Future<Output = Result<Option<AnnouncedShift>, CoreError>> + Send;

    fn save_handover(
        &self,
        shift: &AnnouncedShift,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}
