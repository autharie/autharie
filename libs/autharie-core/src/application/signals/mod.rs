use autharie_auth::Identity;
use autharie_domain::incidents::service::announce_all_signals_closed;
use autharie_domain::oncall::feed::{announce_signal_close, announce_signal_write};
use autharie_domain::signals::{
    Signal, SignalKind, SignalSubject,
    notification::{
        DeliveryFailure, SignalNotification, SignalNotificationId, SignalNotificationService,
        SignalNotificationServiceImpl,
    },
    ports::{SignalListPage, SignalRepository},
};
use autharie_macros::transactional;
use chrono::{DateTime, Utc};

use crate::{AutharieService, CoreError, policy::PlatformRightsPolicy};

impl AutharieService {
    #[transactional(signal, oncall_event, incident)]
    pub async fn write_signal(&self, signal: Signal) -> Result<(), CoreError> {
        let written = signal_repository.write(signal).await?;
        announce_signal_write(&oncall_event_repository, &incident_repository, written).await
    }

    #[transactional(signal, oncall_event, incident)]
    pub async fn close_signal(&self, dedup_key: &str, at: DateTime<Utc>) -> Result<(), CoreError> {
        let closed = signal_repository.close(dedup_key, at).await?;
        announce_all_signals_closed(
            &incident_repository,
            &oncall_event_repository,
            closed.as_ref(),
            at,
        )
        .await?;
        announce_signal_close(&oncall_event_repository, closed, at).await
    }

    /// The dedup keys of the open signals of one kind, for a probe that closes
    /// what it no longer sees. Takes no `Identity`: only background probes call
    /// it.
    #[transactional(signal)]
    pub async fn open_signal_keys(&self, kind: SignalKind) -> Result<Vec<String>, CoreError> {
        let mut keys = Vec::new();
        let mut cursor = None;
        loop {
            let page = signal_repository
                .list_open(Some(kind), None, 200, cursor)
                .await?;
            keys.extend(page.signals.into_iter().map(|signal| signal.dedup_key));
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => return Ok(keys),
            }
        }
    }

    #[transactional(signal)]
    pub async fn list_open_signals(
        &self,
        identity: Identity,
        kind_filter: Option<SignalKind>,
        subject_filter: Option<SignalSubject>,
        limit: usize,
        cursor: Option<String>,
    ) -> Result<SignalListPage, CoreError> {
        let service = autharie_domain::signals::service::SignalServiceImpl::new(
            signal_repository,
            PlatformRightsPolicy::new(),
        );

        service
            .list_open_signals(identity, kind_filter, subject_filter, limit, cursor)
            .await
    }
}

impl SignalNotificationService for AutharieService {
    #[transactional(signal_notification)]
    async fn claim_due_signal_notifications(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<SignalNotification>, CoreError> {
        SignalNotificationServiceImpl::new(signal_notification_repository)
            .claim_due_signal_notifications(now)
            .await
    }

    #[transactional(signal_notification)]
    async fn mark_signal_notification_sent(
        &self,
        id: SignalNotificationId,
        at: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        SignalNotificationServiceImpl::new(signal_notification_repository)
            .mark_signal_notification_sent(id, at)
            .await
    }

    #[transactional(signal_notification)]
    async fn reschedule_signal_notification(
        &self,
        notification: &SignalNotification,
        failure: &DeliveryFailure,
        now: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        SignalNotificationServiceImpl::new(signal_notification_repository)
            .reschedule_signal_notification(notification, failure, now)
            .await
    }
}
