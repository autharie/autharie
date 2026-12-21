use std::future::Future;

use chrono::{DateTime, Utc};

use crate::CoreError;

use super::{
    Signal, SignalId, SignalKind, SignalSubject,
    notification::{SignalNotification, SignalNotificationId},
};

#[cfg_attr(test, mockall::automock)]
pub trait SignalRepository: Send + Sync {
    fn write(&self, signal: Signal) -> impl Future<Output = Result<SignalWrite, CoreError>> + Send;

    fn close(
        &self,
        dedup_key: &str,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<Option<Signal>, CoreError>> + Send;

    fn get(&self, id: SignalId) -> impl Future<Output = Result<Option<Signal>, CoreError>> + Send;

    fn list_open(
        &self,
        kind_filter: Option<SignalKind>,
        subject_filter: Option<SignalSubject>,
        limit: usize,
        cursor: Option<String>,
    ) -> impl Future<Output = Result<SignalListPage, CoreError>> + Send;
}

/// What a write did. Only `Opened` is a transition: a signal that was already
/// open is refreshed and nobody has anything new to learn.
#[derive(Debug, Clone, PartialEq)]
pub enum SignalWrite {
    Opened(Signal),
    Refreshed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SignalListPage {
    pub signals: Vec<Signal>,
    pub next_cursor: Option<String>,
}

#[cfg_attr(test, mockall::automock)]
pub trait SignalNotificationRepository: Send + Sync {
    /// Marks every pending notification created before `cutoff` expired, and
    /// every pending close whose open will never be sent.
    fn expire_older_than(
        &self,
        cutoff: DateTime<Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    /// Leases up to `limit` due notifications until `lease_until`, oldest
    /// first, skipping any that waits behind an older pending one of the same
    /// signal.
    fn claim_due(
        &self,
        now: DateTime<Utc>,
        limit: usize,
        lease_until: DateTime<Utc>,
    ) -> impl Future<Output = Result<Vec<SignalNotification>, CoreError>> + Send;

    fn mark_sent(
        &self,
        id: SignalNotificationId,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn reschedule(
        &self,
        id: SignalNotificationId,
        attempts: i32,
        next_attempt_at: DateTime<Utc>,
        error: &str,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}
