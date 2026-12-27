use std::str::FromStr;
use std::sync::{Arc, Mutex};

use autharie_auth::User;
use uuid::Uuid;

use crate::{
    audit::fleet::fixtures::Recording,
    oncall::{
        events::{OncallEvent, OncallEventId},
        feed::ConsumerName,
        links::ChatUserId,
        schedule::{
            SwapState,
            tests::{rotation_of, sub, utc},
        },
    },
    platform::PlatformRights,
};

use super::*;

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
struct Feed(Arc<Mutex<Vec<(OncallEventKind, serde_json::Value)>>>);

impl OncallEventRepository for Feed {
    async fn append(
        &self,
        kind: OncallEventKind,
        data: serde_json::Value,
        at: DateTime<Utc>,
    ) -> Result<OncallEvent, CoreError> {
        let mut events = self.0.lock().unwrap();
        events.push((kind, data.clone()));
        Ok(OncallEvent {
            id: OncallEventId(Uuid::new_v4()),
            sequence: events.len() as i64,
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

#[derive(Clone, Default)]
struct Store {
    rotation: Arc<Mutex<Option<Rotation>>>,
    overrides: Arc<Mutex<Vec<Override>>>,
    swaps: Arc<Mutex<Vec<Swap>>>,
    links: Arc<Mutex<Vec<(OperatorSubject, ChatUserId)>>>,
}

impl ScheduleRepository for Store {
    async fn rotation(&self) -> Result<Option<Rotation>, CoreError> {
        Ok(self.rotation.lock().unwrap().clone())
    }

    async fn rotation_for_update(&self) -> Result<Option<Rotation>, CoreError> {
        self.rotation().await
    }

    async fn save_rotation(&self, rotation: &Rotation, _: DateTime<Utc>) -> Result<(), CoreError> {
        *self.rotation.lock().unwrap() = Some(rotation.clone());
        Ok(())
    }

    async fn overrides_overlapping(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<Override>, CoreError> {
        Ok(self
            .overrides
            .lock()
            .unwrap()
            .iter()
            .filter(|o| o.starts_at < to && o.ends_at > from)
            .cloned()
            .collect())
    }

    async fn find_override(&self, id: OverrideId) -> Result<Option<Override>, CoreError> {
        Ok(self
            .overrides
            .lock()
            .unwrap()
            .iter()
            .find(|o| o.id == id)
            .cloned())
    }

    async fn insert_override(
        &self,
        replacement: &Override,
        _: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        self.overrides.lock().unwrap().push(replacement.clone());
        Ok(())
    }

    async fn delete_override(&self, id: OverrideId) -> Result<bool, CoreError> {
        let mut all = self.overrides.lock().unwrap();
        let before = all.len();
        all.retain(|o| o.id != id);
        Ok(all.len() < before)
    }

    async fn insert_swap(&self, swap: &Swap) -> Result<(), CoreError> {
        self.swaps.lock().unwrap().push(swap.clone());
        Ok(())
    }

    async fn find_swap_for_update(&self, id: SwapId) -> Result<Option<Swap>, CoreError> {
        Ok(self
            .swaps
            .lock()
            .unwrap()
            .iter()
            .find(|s| s.id == id)
            .cloned())
    }

    async fn save_swap(&self, swap: &Swap) -> Result<(), CoreError> {
        let mut all = self.swaps.lock().unwrap();
        if let Some(stored) = all.iter_mut().find(|s| s.id == swap.id) {
            *stored = swap.clone();
        }
        Ok(())
    }

    async fn discord_ids(
        &self,
        subjects: &[&OperatorSubject],
    ) -> Result<Vec<(OperatorSubject, ChatUserId)>, CoreError> {
        Ok(self
            .links
            .lock()
            .unwrap()
            .iter()
            .filter(|(subject, _)| subjects.contains(&subject))
            .cloned()
            .collect())
    }

    async fn subject_of_discord(
        &self,
        chat_user: &ChatUserId,
    ) -> Result<Option<OperatorSubject>, CoreError> {
        Ok(self
            .links
            .lock()
            .unwrap()
            .iter()
            .find(|(_, user)| user == chat_user)
            .map(|(subject, _)| subject.clone()))
    }
}

fn operator(id: &str) -> Identity {
    Identity::User(User {
        scopes: Vec::new(),
        act: None,
        id: id.to_string(),
        username: "op".to_string(),
        email: None,
        name: None,
        roles: vec![],
    })
}

fn now() -> DateTime<Utc> {
    utc("2027-03-02T10:00:00Z")
}

fn seeded() -> Store {
    let store = Store::default();
    *store.rotation.lock().unwrap() = Some(rotation_of(&["alice", "bob", "carol"], "2027-03-01"));
    store
        .links
        .lock()
        .unwrap()
        .push((sub("carol"), ChatUserId::from_str("4242").unwrap()));
    store
        .links
        .lock()
        .unwrap()
        .push((sub("alice"), ChatUserId::from_str("1111").unwrap()));
    store
}

fn service(
    store: Store,
) -> (
    ScheduleServiceImpl<Store, Feed, Recording, Allowing>,
    Feed,
    Recording,
) {
    let feed = Feed::default();
    let audit = Recording::new();
    (
        ScheduleServiceImpl::new(store, feed.clone(), audit.clone(), Allowing),
        feed,
        audit,
    )
}

#[tokio::test]
async fn now_names_who_is_on_call_with_their_discord_id() {
    let (service, _, _) = service(seeded());

    let current = service
        .now(operator("alice"), utc("2027-03-16T12:00:00Z"))
        .await
        .unwrap();

    assert_eq!(current.primary.subject, "carol");
    assert_eq!(current.primary.discord_user_id.as_deref(), Some("4242"));
    assert_eq!(current.secondary.unwrap().subject, "alice");
}

#[tokio::test]
async fn now_without_a_rotation_says_so() {
    let (service, _, _) = service(Store::default());

    let error = service.now(operator("alice"), now()).await.unwrap_err();

    assert!(matches!(&error, CoreError::ScheduleNotFound { reason } if reason == "no rotation"));
}

#[tokio::test]
async fn reading_and_writing_follow_the_policy() {
    let denied = ScheduleServiceImpl::new(seeded(), Feed::default(), Recording::new(), Denying);

    assert!(denied.now(operator("alice"), now()).await.is_err());
    assert!(
        denied
            .save_rotation(
                operator("alice"),
                rotation_of(&["alice"], "2027-03-01"),
                now()
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn an_unlinked_discord_account_is_not_found() {
    let (service, _, _) = service(seeded());
    let request = OverrideRequest {
        role: Role::Primary,
        person: PersonRef::Discord(ChatUserId::from_str("999").unwrap()),
        starts_at: utc("2027-03-03T00:00:00Z"),
        ends_at: utc("2027-03-04T00:00:00Z"),
        reason: None,
    };

    let error = service
        .create_override(operator("alice"), request, now())
        .await
        .unwrap_err();

    assert!(matches!(error, CoreError::ScheduleNotFound { .. }));
}

#[tokio::test]
async fn an_override_by_discord_id_is_stored_and_audited() {
    let store = seeded();
    let (service, _, audit) = service(store.clone());
    let request = OverrideRequest {
        role: Role::Primary,
        person: PersonRef::Discord(ChatUserId::from_str("4242").unwrap()),
        starts_at: utc("2027-03-03T00:00:00Z"),
        ends_at: utc("2027-03-04T00:00:00Z"),
        reason: Some("congé".to_string()),
    };

    let view = service
        .create_override(operator("alice"), request, now())
        .await
        .unwrap();

    assert_eq!(view.person.subject, "carol");
    assert_eq!(store.overrides.lock().unwrap().len(), 1);
    assert_eq!(audit.only().action, FleetAuditAction::OncallOverrideCreated);
}

#[tokio::test]
async fn a_swap_request_is_announced_with_its_actions() {
    let store = seeded();
    let (service, feed, _) = service(store.clone());

    let view = service
        .request_swap(
            operator("bob"),
            Role::Primary,
            utc("2027-03-08T09:00:00Z"),
            PersonRef::Subject(sub("alice")),
            now(),
        )
        .await
        .unwrap();

    assert_eq!(view.state, SwapState::Pending);
    assert_eq!(view.actions.len(), 2);
    let events = feed.0.lock().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0, OncallEventKind::OncallSwapRequested);
    assert_eq!(events[0].1["swap"]["target"]["discord_user_id"], "1111");
}

#[tokio::test]
async fn only_the_target_accepts_and_accepting_creates_the_override() {
    let store = seeded();
    let (service, _, audit) = service(store.clone());
    let swap = service
        .request_swap(
            operator("bob"),
            Role::Primary,
            utc("2027-03-08T09:00:00Z"),
            PersonRef::Subject(sub("alice")),
            now(),
        )
        .await
        .unwrap();

    let by_requester = service.accept_swap(operator("bob"), swap.id, now()).await;
    assert!(matches!(
        by_requester,
        Err(CoreError::PermissionDenied { .. })
    ));
    assert!(store.overrides.lock().unwrap().is_empty());

    let accepted = service
        .accept_swap(operator("alice"), swap.id, now())
        .await
        .unwrap();

    assert_eq!(accepted.state, SwapState::Accepted);
    assert!(accepted.actions.is_empty());
    let overrides = store.overrides.lock().unwrap();
    assert_eq!(overrides.len(), 1);
    assert_eq!(overrides[0].subject, sub("alice"));
    assert_eq!(audit.only().action, FleetAuditAction::OncallSwapAccepted);
}

#[tokio::test]
async fn a_refused_swap_creates_nothing() {
    let store = seeded();
    let (service, _, _) = service(store.clone());
    let swap = service
        .request_swap(
            operator("bob"),
            Role::Primary,
            utc("2027-03-08T09:00:00Z"),
            PersonRef::Subject(sub("alice")),
            now(),
        )
        .await
        .unwrap();

    let refused = service
        .refuse_swap(operator("alice"), swap.id, now())
        .await
        .unwrap();

    assert_eq!(refused.state, SwapState::Refused);
    assert!(store.overrides.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_swap_cannot_be_accepted_once_its_shift_started() {
    let store = seeded();
    let (service, _, _) = service(store.clone());
    let swap = service
        .request_swap(
            operator("bob"),
            Role::Primary,
            utc("2027-03-08T09:00:00Z"),
            PersonRef::Subject(sub("alice")),
            now(),
        )
        .await
        .unwrap();

    let late = service
        .accept_swap(operator("alice"), swap.id, utc("2027-03-08T09:00:00Z"))
        .await;

    assert!(matches!(late, Err(CoreError::ScheduleRefused { .. })));
}

#[tokio::test]
async fn saving_a_rotation_is_audited_and_replaces_the_previous_one() {
    let store = seeded();
    let (service, _, audit) = service(store.clone());

    let view = service
        .save_rotation(
            operator("alice"),
            rotation_of(&["bob", "alice"], "2027-03-01"),
            now(),
        )
        .await
        .unwrap();

    assert_eq!(view.members.len(), 2);
    assert_eq!(view.handover.time, "10:00");
    assert_eq!(view.handover.timezone, "Europe/Paris");
    assert_eq!(view.handover.weekday, "monday");
    assert_eq!(audit.only().action, FleetAuditAction::OncallRotationSaved);
}

#[tokio::test]
async fn a_rotation_that_breaks_an_override_is_refused() {
    let store = seeded();
    let (service, _, _) = service(store.clone());
    let request = OverrideRequest {
        role: Role::Secondary,
        person: PersonRef::Subject(sub("alice")),
        starts_at: utc("2027-03-16T00:00:00Z"),
        ends_at: utc("2027-03-17T00:00:00Z"),
        reason: None,
    };
    service
        .create_override(operator("alice"), request, now())
        .await
        .unwrap();

    let result = service
        .save_rotation(
            operator("alice"),
            rotation_of(&["alice", "bob"], "2027-03-15"),
            now(),
        )
        .await;

    assert!(matches!(result, Err(CoreError::ScheduleRefused { .. })));
}

#[tokio::test]
async fn deleting_an_override_removes_it_and_is_audited() {
    let store = seeded();
    let (service, _, audit) = service(store.clone());
    let request = OverrideRequest {
        role: Role::Primary,
        person: PersonRef::Subject(sub("carol")),
        starts_at: utc("2027-03-03T00:00:00Z"),
        ends_at: utc("2027-03-04T00:00:00Z"),
        reason: None,
    };
    let created = service
        .create_override(operator("alice"), request, now())
        .await
        .unwrap();

    service
        .delete_override(operator("alice"), created.id, now())
        .await
        .unwrap();

    assert!(store.overrides.lock().unwrap().is_empty());
    assert_eq!(audit.entries().len(), 2);
}
