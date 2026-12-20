//! Notifications of signal transitions.
//!
//! Every open and every close of a signal queues one notification, written by
//! the signal repository in the same statement as the transition. A worker
//! delivers them in order, one signal at a time, and gives up on anything
//! older than [`MAX_AGE`]: a message about an outage that ended an hour ago is
//! noise, and turning delivery on later must not replay the backlog.

use std::{fmt, future::Future, str::FromStr, time::Duration as StdDuration};

use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

use crate::CoreError;

use super::{SignalKind, ports::SignalNotificationRepository};

pub const MAX_AGE: Duration = Duration::hours(1);

const LEASE: Duration = Duration::minutes(2);
const BATCH: usize = 20;
const FIRST_RETRY_SECONDS: i64 = 15;
const LONGEST_RETRY: Duration = Duration::minutes(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SignalNotificationId(pub Uuid);

impl fmt::Display for SignalNotificationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    Opened,
    Closed,
}

impl Transition {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Opened => "opened",
            Self::Closed => "closed",
        }
    }
}

impl FromStr for Transition {
    type Err = CoreError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "opened" => Ok(Self::Opened),
            "closed" => Ok(Self::Closed),
            other => Err(CoreError::InternalError(format!(
                "unknown signal transition '{other}'"
            ))),
        }
    }
}

/// A notification ready to be sent, with what the message needs from its
/// signal.
#[derive(Debug, Clone, PartialEq)]
pub struct SignalNotification {
    pub id: SignalNotificationId,
    pub transition: Transition,
    pub attempts: i32,
    pub kind: SignalKind,
    pub message: String,
    pub opened_at: DateTime<Utc>,
    pub closed_at: Option<DateTime<Utc>>,
}

impl SignalNotification {
    /// Whether the message should page.
    pub fn pages(&self) -> bool {
        self.transition == Transition::Opened && self.kind.pages()
    }
}

/// Why a delivery did not go through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryFailure {
    /// The receiver asked to wait this long before the next call.
    RateLimited(StdDuration),
    /// Anything else, described without the destination.
    Failed(String),
}

impl fmt::Display for DeliveryFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RateLimited(wait) => write!(f, "rate limited for {} ms", wait.as_millis()),
            Self::Failed(reason) => f.write_str(reason),
        }
    }
}

/// When the next attempt is due after `failure`, the `attempts`-th failure in
/// a row.
pub fn next_attempt_at(
    failure: &DeliveryFailure,
    attempts: i32,
    now: DateTime<Utc>,
) -> DateTime<Utc> {
    let wait = match failure {
        DeliveryFailure::RateLimited(wait) => Duration::from_std(*wait).unwrap_or(LONGEST_RETRY),
        DeliveryFailure::Failed(_) => {
            let exponent = u32::try_from(attempts.saturating_sub(1))
                .unwrap_or(0)
                .min(10);
            Duration::seconds(FIRST_RETRY_SECONDS.saturating_mul(1 << exponent)).min(LONGEST_RETRY)
        }
    };
    now + wait
}

pub trait SignalNotificationService: Send + Sync {
    /// Expires what is too old to send, then leases the next batch.
    fn claim_due_signal_notifications(
        &self,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<Vec<SignalNotification>, CoreError>> + Send;

    fn mark_signal_notification_sent(
        &self,
        id: SignalNotificationId,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn reschedule_signal_notification(
        &self,
        notification: &SignalNotification,
        failure: &DeliveryFailure,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}

pub struct SignalNotificationServiceImpl<R: SignalNotificationRepository> {
    notifications: R,
}

impl<R: SignalNotificationRepository> SignalNotificationServiceImpl<R> {
    pub fn new(notifications: R) -> Self {
        Self { notifications }
    }
}

impl<R: SignalNotificationRepository> SignalNotificationService
    for SignalNotificationServiceImpl<R>
{
    async fn claim_due_signal_notifications(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<SignalNotification>, CoreError> {
        self.notifications.expire_older_than(now - MAX_AGE).await?;
        self.notifications.claim_due(now, BATCH, now + LEASE).await
    }

    async fn mark_signal_notification_sent(
        &self,
        id: SignalNotificationId,
        at: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        self.notifications.mark_sent(id, at).await
    }

    async fn reschedule_signal_notification(
        &self,
        notification: &SignalNotification,
        failure: &DeliveryFailure,
        now: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        let attempts = notification.attempts.saturating_add(1);
        self.notifications
            .reschedule(
                notification.id,
                attempts,
                next_attempt_at(failure, attempts, now),
                &failure.to_string(),
            )
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signals::ports::MockSignalNotificationRepository;

    fn at(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + seconds, 0).unwrap()
    }

    fn notification(kind: SignalKind, transition: Transition) -> SignalNotification {
        SignalNotification {
            id: SignalNotificationId(Uuid::new_v4()),
            transition,
            attempts: 0,
            kind,
            message: "Deployment demo did not respond".to_string(),
            opened_at: at(0),
            closed_at: None,
        }
    }

    #[test]
    fn only_the_open_of_an_outage_pages() {
        assert!(notification(SignalKind::DeploymentUnreachable, Transition::Opened).pages());
        assert!(!notification(SignalKind::DeploymentUnreachable, Transition::Closed).pages());
        assert!(!notification(SignalKind::BackupFailed, Transition::Opened).pages());
    }

    #[test]
    fn a_rate_limit_waits_as_long_as_asked() {
        let failure = DeliveryFailure::RateLimited(StdDuration::from_secs(2));

        assert_eq!(next_attempt_at(&failure, 1, at(0)), at(2));
    }

    #[test]
    fn failures_back_off_up_to_five_minutes() {
        let failure = DeliveryFailure::Failed("the endpoint answered 500".to_string());

        assert_eq!(next_attempt_at(&failure, 1, at(0)), at(15));
        assert_eq!(next_attempt_at(&failure, 2, at(0)), at(30));
        assert_eq!(next_attempt_at(&failure, 3, at(0)), at(60));
        assert_eq!(next_attempt_at(&failure, 9, at(0)), at(300));
        assert_eq!(next_attempt_at(&failure, i32::MAX, at(0)), at(300));
    }

    #[test]
    fn every_transition_round_trips_through_its_name() {
        for transition in [Transition::Opened, Transition::Closed] {
            assert_eq!(
                transition.as_str().parse::<Transition>().unwrap(),
                transition
            );
        }
    }

    #[tokio::test]
    async fn claiming_expires_what_is_older_than_an_hour_first() {
        let mut repository = MockSignalNotificationRepository::new();
        let mut sequence = mockall::Sequence::new();
        repository
            .expect_expire_older_than()
            .withf(|cutoff| *cutoff == at(0))
            .times(1)
            .in_sequence(&mut sequence)
            .returning(|_| Box::pin(async { Ok(()) }));
        repository
            .expect_claim_due()
            .withf(|now, _, lease| *now == at(3600) && *lease == at(3600 + 120))
            .times(1)
            .in_sequence(&mut sequence)
            .returning(|_, _, _| Box::pin(async { Ok(vec![]) }));

        let claimed = SignalNotificationServiceImpl::new(repository)
            .claim_due_signal_notifications(at(3600))
            .await
            .unwrap();

        assert!(claimed.is_empty());
    }

    #[tokio::test]
    async fn a_failure_counts_the_attempt_and_records_why() {
        let mut repository = MockSignalNotificationRepository::new();
        repository
            .expect_reschedule()
            .withf(|_, attempts, next, error| {
                *attempts == 1 && *next == at(15) && error == "the endpoint answered 500"
            })
            .times(1)
            .returning(|_, _, _, _| Box::pin(async { Ok(()) }));

        SignalNotificationServiceImpl::new(repository)
            .reschedule_signal_notification(
                &notification(SignalKind::BackupFailed, Transition::Opened),
                &DeliveryFailure::Failed("the endpoint answered 500".to_string()),
                at(0),
            )
            .await
            .unwrap();
    }
}
