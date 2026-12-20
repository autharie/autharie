use autharie_auth::Identity;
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
    #[transactional(signal)]
    pub async fn write_signal(&self, signal: Signal) -> Result<(), CoreError> {
        signal_repository.write(signal).await
    }

    #[transactional(signal)]
    pub async fn close_signal(&self, dedup_key: &str, at: DateTime<Utc>) -> Result<(), CoreError> {
        signal_repository.close(dedup_key, at).await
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
