//! Reading the event feed, and confirming how far a client has read.

use std::{fmt, future::Future};

use autharie_auth::Identity;
use chrono::{DateTime, Utc};
use serde::Serialize;
use utoipa::ToSchema;

use crate::{
    CoreError,
    incidents::{actions::signal_actions, ports::IncidentRepository},
    platform::{PlatformRight, ports::PlatformPolicy},
    signals::{Signal, ports::SignalWrite},
};

use super::{
    actions::{OPTION_LIMIT, OfferedAction},
    events::{OncallEvent, OncallEventKind},
};

pub const MAX_LIMIT: usize = 100;
pub const MAX_CONSUMER_LEN: usize = 100;

/// Who follows the feed. A cursor belongs to one consumer, so two clients
/// never move each other's.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConsumerName(String);

impl ConsumerName {
    pub fn new(name: &str) -> Result<Self, CoreError> {
        if name.is_empty() || name.chars().count() > MAX_CONSUMER_LEN {
            return Err(CoreError::InvalidOncallFeed {
                reason: format!("a consumer name is 1 to {MAX_CONSUMER_LEN} characters"),
            });
        }
        Ok(Self(name.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ConsumerName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg_attr(test, mockall::automock)]
pub trait OncallEventRepository: Send + Sync {
    fn append(
        &self,
        kind: OncallEventKind,
        data: serde_json::Value,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<OncallEvent, CoreError>> + Send;

    fn list_after(
        &self,
        after: i64,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<OncallEvent>, CoreError>> + Send;

    /// Zero when the consumer has confirmed nothing yet.
    fn cursor(
        &self,
        consumer: &ConsumerName,
    ) -> impl Future<Output = Result<i64, CoreError>> + Send;

    /// Keeps the greatest sequence ever confirmed and returns it.
    fn confirm(
        &self,
        consumer: &ConsumerName,
        sequence: i64,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<i64, CoreError>> + Send;

    /// Deletes the events every consumer has confirmed and that are older
    /// than `confirmed_before`.
    fn purge(
        &self,
        confirmed_before: DateTime<Utc>,
    ) -> impl Future<Output = Result<u64, CoreError>> + Send;
}

/// A signal as an event carries it: the signal itself, and what a client may
/// offer on it.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct SignalView {
    pub signal: Signal,
    pub actions: Vec<OfferedAction>,
}

impl SignalView {
    pub fn of(signal: Signal) -> Self {
        Self {
            signal,
            actions: Vec::new(),
        }
    }

    fn data(self) -> Result<serde_json::Value, CoreError> {
        serde_json::to_value(self)
            .map_err(|e| CoreError::InternalError(format!("signal event payload: {e}")))
    }
}

/// Writes `signal.opened` when a write actually opened a signal.
pub async fn announce_signal_write<E: OncallEventRepository, I: IncidentRepository>(
    events: &E,
    incidents: &I,
    write: SignalWrite,
) -> Result<(), CoreError> {
    let SignalWrite::Opened(signal) = write else {
        return Ok(());
    };
    let at = signal.opened_at;
    let open = incidents.recent_open(OPTION_LIMIT).await?;
    let actions = signal_actions(&signal, &open)?;
    events
        .append(
            OncallEventKind::SignalOpened,
            SignalView { signal, actions }.data()?,
            at,
        )
        .await?;
    Ok(())
}

/// Writes `signal.closed` when a close actually closed a signal.
pub async fn announce_signal_close<E: OncallEventRepository>(
    events: &E,
    closed: Option<Signal>,
    at: DateTime<Utc>,
) -> Result<(), CoreError> {
    let Some(signal) = closed else {
        return Ok(());
    };
    events
        .append(
            OncallEventKind::SignalClosed,
            SignalView::of(signal).data()?,
            at,
        )
        .await?;
    Ok(())
}

/// Who may follow the feed: an operator, or the on-call bot's own identity.
/// The bot holds no platform right, so it is admitted here rather than
/// through the policy.
pub(crate) async fn require_feed_reader<P: PlatformPolicy>(
    policy: &P,
    identity: Identity,
) -> Result<(), CoreError> {
    if identity.is_oncall_bot() {
        return Ok(());
    }
    policy.require(identity, PlatformRight::ViewEstate).await
}

pub struct OncallFeedServiceImpl<R, P>
where
    R: OncallEventRepository,
    P: PlatformPolicy,
{
    events: R,
    policy: P,
}

impl<R, P> OncallFeedServiceImpl<R, P>
where
    R: OncallEventRepository,
    P: PlatformPolicy,
{
    pub fn new(events: R, policy: P) -> Self {
        Self { events, policy }
    }

    pub async fn list_events(
        &self,
        identity: Identity,
        after: i64,
        limit: usize,
    ) -> Result<Vec<OncallEvent>, CoreError> {
        if after < 0 {
            return Err(CoreError::InvalidOncallFeed {
                reason: "after cannot be negative".to_string(),
            });
        }
        if limit == 0 || limit > MAX_LIMIT {
            return Err(CoreError::InvalidOncallFeed {
                reason: format!("limit is 1 to {MAX_LIMIT}"),
            });
        }
        require_feed_reader(&self.policy, identity).await?;
        self.events.list_after(after, limit).await
    }

    pub async fn cursor(&self, identity: Identity) -> Result<i64, CoreError> {
        let consumer = ConsumerName::new(identity.id())?;
        require_feed_reader(&self.policy, identity).await?;
        self.events.cursor(&consumer).await
    }

    pub async fn confirm(
        &self,
        identity: Identity,
        sequence: i64,
        at: DateTime<Utc>,
    ) -> Result<i64, CoreError> {
        if sequence < 0 {
            return Err(CoreError::InvalidOncallFeed {
                reason: "a sequence cannot be negative".to_string(),
            });
        }
        let consumer = ConsumerName::new(identity.id())?;
        require_feed_reader(&self.policy, identity).await?;
        self.events.confirm(&consumer, sequence, at).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use autharie_auth::User;
    use uuid::Uuid;

    use crate::{
        dataplane::value_objects::DataPlaneId,
        incidents::ports::MockIncidentRepository,
        platform::{PlatformRights, ports::PlatformPolicy},
        signals::{SignalId, SignalKind, SignalSubject},
    };

    use super::{super::events::OncallEventId, *};

    struct Allowing;

    impl PlatformPolicy for Allowing {
        async fn require(&self, _: Identity, _: PlatformRight) -> Result<(), CoreError> {
            Ok(())
        }

        async fn rights_of(&self, _: Identity) -> Result<PlatformRights, CoreError> {
            Ok(PlatformRights::everything())
        }
    }

    struct Denying;

    impl PlatformPolicy for Denying {
        async fn require(&self, _: Identity, _: PlatformRight) -> Result<(), CoreError> {
            Err(CoreError::PermissionDenied {
                reason: "no".to_string(),
            })
        }

        async fn rights_of(&self, _: Identity) -> Result<PlatformRights, CoreError> {
            Ok(PlatformRights::everything())
        }
    }

    #[derive(Clone, Default)]
    struct Recorded(Arc<Mutex<Vec<OncallEventKind>>>);

    impl OncallEventRepository for Recorded {
        async fn append(
            &self,
            kind: OncallEventKind,
            data: serde_json::Value,
            at: DateTime<Utc>,
        ) -> Result<OncallEvent, CoreError> {
            let mut kinds = self.0.lock().unwrap();
            kinds.push(kind);
            Ok(OncallEvent {
                id: OncallEventId(Uuid::new_v4()),
                sequence: kinds.len() as i64,
                kind,
                at,
                data,
            })
        }

        async fn list_after(&self, _: i64, _: usize) -> Result<Vec<OncallEvent>, CoreError> {
            Ok(Vec::new())
        }

        async fn cursor(&self, _: &ConsumerName) -> Result<i64, CoreError> {
            Ok(0)
        }

        async fn confirm(
            &self,
            _: &ConsumerName,
            sequence: i64,
            _: DateTime<Utc>,
        ) -> Result<i64, CoreError> {
            Ok(sequence)
        }

        async fn purge(&self, _: DateTime<Utc>) -> Result<u64, CoreError> {
            Ok(0)
        }
    }

    fn bot(id: &str) -> Identity {
        Identity::Client(autharie_auth::Client {
            id: id.to_string(),
            client_id: "autharie-oncall-bot".to_string(),
            roles: vec![autharie_auth::ONCALL_BOT_ROLE.to_string()],
            scopes: Vec::new(),
            act: None,
        })
    }

    fn identity(id: &str) -> Identity {
        Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: id.to_string(),
            username: "u".to_string(),
            email: None,
            name: None,
            roles: vec![],
        })
    }

    fn signal() -> Signal {
        Signal::open(
            SignalId(Uuid::new_v4()),
            SignalKind::DataplaneHeartbeatStale,
            SignalSubject::Dataplane {
                id: DataPlaneId(Uuid::new_v4()),
            },
            "key".to_string(),
            "stale".to_string(),
            Utc::now(),
        )
    }

    #[test]
    fn a_consumer_name_is_one_to_a_hundred_characters() {
        assert!(ConsumerName::new("").is_err());
        assert!(ConsumerName::new(&"a".repeat(101)).is_err());
        assert!(ConsumerName::new(&"a".repeat(100)).is_ok());
        assert_eq!(ConsumerName::new("bot").unwrap().as_str(), "bot");
    }

    fn no_open_incident() -> MockIncidentRepository {
        let mut incidents = MockIncidentRepository::new();
        incidents
            .expect_recent_open()
            .returning(|_| Box::pin(async { Ok(Vec::new()) }));
        incidents
    }

    #[tokio::test]
    async fn an_opened_signal_writes_one_event() {
        let events = Recorded::default();

        announce_signal_write(&events, &no_open_incident(), SignalWrite::Opened(signal()))
            .await
            .unwrap();

        assert_eq!(*events.0.lock().unwrap(), [OncallEventKind::SignalOpened]);
    }

    #[tokio::test]
    async fn an_opened_signal_offers_to_open_an_incident() {
        let mut events = MockOncallEventRepository::new();
        events
            .expect_append()
            .times(1)
            .withf(|kind, data, _| {
                let ids: Vec<&str> = data["actions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|action| action["id"].as_str().unwrap())
                    .collect();
                *kind == OncallEventKind::SignalOpened && ids == ["incident.open_from_signal"]
            })
            .returning(|kind, data, at| {
                Box::pin(async move {
                    Ok(OncallEvent {
                        id: OncallEventId(Uuid::new_v4()),
                        sequence: 1,
                        kind,
                        at,
                        data,
                    })
                })
            });

        announce_signal_write(&events, &no_open_incident(), SignalWrite::Opened(signal()))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_refreshed_signal_writes_nothing() {
        let events = Recorded::default();
        let mut incidents = MockIncidentRepository::new();
        incidents.expect_recent_open().never();

        announce_signal_write(&events, &incidents, SignalWrite::Refreshed)
            .await
            .unwrap();

        assert!(events.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_close_writes_an_event_only_when_something_closed() {
        let events = Recorded::default();

        announce_signal_close(&events, None, Utc::now())
            .await
            .unwrap();
        assert!(events.0.lock().unwrap().is_empty());

        announce_signal_close(&events, Some(signal()), Utc::now())
            .await
            .unwrap();
        assert_eq!(*events.0.lock().unwrap(), [OncallEventKind::SignalClosed]);
    }

    #[test]
    fn a_signal_view_carries_the_signal_and_an_empty_action_list() {
        let value = SignalView::of(signal()).data().unwrap();

        assert_eq!(value["actions"], serde_json::json!([]));
        assert_eq!(value["signal"]["dedup_key"], "key");
    }

    #[tokio::test]
    async fn confirming_returns_what_the_repository_stored() {
        let mut events = MockOncallEventRepository::new();
        events
            .expect_confirm()
            .withf(|consumer, sequence, _| consumer.as_str() == "bot-1" && *sequence == 3)
            .times(1)
            .returning(|_, _, _| Box::pin(async { Ok(9) }));
        let service = OncallFeedServiceImpl::new(events, Allowing);

        let stored = service
            .confirm(identity("bot-1"), 3, Utc::now())
            .await
            .unwrap();

        assert_eq!(stored, 9);
    }

    #[tokio::test]
    async fn the_limit_is_one_to_a_hundred() {
        let service = OncallFeedServiceImpl::new(Recorded::default(), Allowing);

        assert!(service.list_events(identity("a"), 0, 0).await.is_err());
        assert!(service.list_events(identity("a"), 0, 101).await.is_err());
        assert!(service.list_events(identity("a"), -1, 10).await.is_err());
        assert!(service.list_events(identity("a"), 0, 100).await.is_ok());
    }

    #[tokio::test]
    async fn a_negative_sequence_is_refused() {
        let service = OncallFeedServiceImpl::new(Recorded::default(), Allowing);

        assert!(
            service
                .confirm(identity("a"), -1, Utc::now())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn reading_the_feed_requires_view_estate() {
        let service = OncallFeedServiceImpl::new(Recorded::default(), Denying);

        assert!(matches!(
            service.list_events(identity("a"), 0, 10).await,
            Err(CoreError::PermissionDenied { .. })
        ));
        assert!(matches!(
            service.cursor(identity("a")).await,
            Err(CoreError::PermissionDenied { .. })
        ));
    }

    #[tokio::test]
    async fn the_bot_follows_the_feed_without_a_platform_right() {
        let service = OncallFeedServiceImpl::new(Recorded::default(), Denying);

        assert!(service.list_events(bot("b"), 0, 10).await.is_ok());
        assert!(service.cursor(bot("b")).await.is_ok());
        assert!(service.confirm(bot("b"), 1, Utc::now()).await.is_ok());
    }

    #[tokio::test]
    async fn an_operator_follows_the_feed_through_the_policy() {
        let service = OncallFeedServiceImpl::new(Recorded::default(), Allowing);

        assert!(service.list_events(identity("o"), 0, 10).await.is_ok());
        assert!(service.cursor(identity("o")).await.is_ok());
        assert!(service.confirm(identity("o"), 1, Utc::now()).await.is_ok());
    }

    #[tokio::test]
    async fn a_user_who_only_carries_the_bot_role_is_refused() {
        let service = OncallFeedServiceImpl::new(Recorded::default(), Denying);
        let user = Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: "u".to_string(),
            username: "u".to_string(),
            email: None,
            name: None,
            roles: vec![autharie_auth::ONCALL_BOT_ROLE.to_string()],
        });

        assert!(matches!(
            service.list_events(user, 0, 10).await,
            Err(CoreError::PermissionDenied { .. })
        ));
    }

    #[tokio::test]
    async fn a_plain_user_is_refused() {
        let service = OncallFeedServiceImpl::new(Recorded::default(), Denying);

        assert!(matches!(
            service.confirm(identity("a"), 1, Utc::now()).await,
            Err(CoreError::PermissionDenied { .. })
        ));
    }
}
