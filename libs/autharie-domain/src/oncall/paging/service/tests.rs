use std::str::FromStr;
use std::sync::{Arc, Mutex};

use autharie_auth::User;
use chrono::NaiveDate;
use uuid::Uuid;

use crate::{
    dataplane::value_objects::DataPlaneId,
    incidents::{
        IncidentNumber, IncidentText, IncidentTitle, NewIncident, Severity,
        ports::MockIncidentRepository,
    },
    oncall::{
        events::{OncallEvent, OncallEventId},
        feed::ConsumerName,
        links::ChatUserId,
        paging::{ports::Unpaged, tick},
        schedule::{Handover, Override, OverrideId, Rotation, ShiftDays, Swap, SwapId},
    },
    platform::PlatformRights,
    signals::{
        SignalKind, SignalSubject,
        ports::{MockSignalRepository, SignalListPage},
    },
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

fn utc(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .unwrap()
        .with_timezone(&Utc)
}

fn sub(name: &str) -> OperatorSubject {
    OperatorSubject::from_str(name).unwrap()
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

#[derive(Clone, Default)]
struct Feed(Arc<Mutex<Vec<(OncallEventKind, serde_json::Value)>>>);

impl Feed {
    fn kinds(&self) -> Vec<OncallEventKind> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .map(|(kind, _)| *kind)
            .collect()
    }

    fn count(&self, kind: OncallEventKind) -> usize {
        self.kinds().into_iter().filter(|k| *k == kind).count()
    }

    fn last(&self, kind: OncallEventKind) -> serde_json::Value {
        self.0
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(k, _)| *k == kind)
            .map(|(_, data)| data.clone())
            .unwrap()
    }
}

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
struct Schedule(Arc<Mutex<Option<Rotation>>>);

impl Schedule {
    fn with_rotation() -> Self {
        let rotation = Rotation::new(
            ["alice", "bob", "carol"].iter().map(|n| sub(n)).collect(),
            ShiftDays::try_from(7).unwrap(),
            Handover::parse("monday", "10:00", "Europe/Paris").unwrap(),
            NaiveDate::from_ymd_opt(2027, 3, 1).unwrap(),
        )
        .unwrap();
        Self(Arc::new(Mutex::new(Some(rotation))))
    }
}

impl ScheduleRepository for Schedule {
    async fn rotation(&self) -> Result<Option<Rotation>, CoreError> {
        Ok(self.0.lock().unwrap().clone())
    }

    async fn rotation_for_update(&self) -> Result<Option<Rotation>, CoreError> {
        self.rotation().await
    }

    async fn save_rotation(&self, _: &Rotation, _: DateTime<Utc>) -> Result<(), CoreError> {
        unreachable!()
    }

    async fn overrides_overlapping(
        &self,
        _: DateTime<Utc>,
        _: DateTime<Utc>,
    ) -> Result<Vec<Override>, CoreError> {
        Ok(Vec::new())
    }

    async fn find_override(&self, _: OverrideId) -> Result<Option<Override>, CoreError> {
        unreachable!()
    }

    async fn insert_override(&self, _: &Override, _: DateTime<Utc>) -> Result<(), CoreError> {
        unreachable!()
    }

    async fn delete_override(&self, _: OverrideId) -> Result<bool, CoreError> {
        unreachable!()
    }

    async fn insert_swap(&self, _: &Swap) -> Result<(), CoreError> {
        unreachable!()
    }

    async fn find_swap_for_update(&self, _: SwapId) -> Result<Option<Swap>, CoreError> {
        unreachable!()
    }

    async fn save_swap(&self, _: &Swap) -> Result<(), CoreError> {
        unreachable!()
    }

    async fn discord_ids(
        &self,
        subjects: &[&OperatorSubject],
    ) -> Result<Vec<(OperatorSubject, ChatUserId)>, CoreError> {
        Ok(subjects
            .iter()
            .filter(|subject| subject.as_str() == "alice")
            .map(|subject| ((*subject).clone(), ChatUserId::from_str("1001").unwrap()))
            .collect())
    }

    async fn subject_of_discord(
        &self,
        _: &ChatUserId,
    ) -> Result<Option<OperatorSubject>, CoreError> {
        unreachable!()
    }
}

#[derive(Default)]
struct PagesState {
    pages: Vec<Page>,
    handover: Option<AnnouncedShift>,
    candidates: Unpaged,
    settled: Vec<PageId>,
    quiet: Vec<IncidentId>,
}

#[derive(Clone, Default)]
struct Pages(Arc<Mutex<PagesState>>);

impl Pages {
    fn page(&self, index: usize) -> Page {
        self.0.lock().unwrap().pages[index].clone()
    }

    fn len(&self) -> usize {
        self.0.lock().unwrap().pages.len()
    }

    fn candidates(&self, incidents: Vec<IncidentId>, signals: Vec<SignalId>) {
        self.0.lock().unwrap().candidates = Unpaged { incidents, signals };
    }
}

impl PageRepository for Pages {
    async fn insert(&self, page: &Page) -> Result<bool, CoreError> {
        let mut state = self.0.lock().unwrap();
        if state.pages.iter().any(|p| p.reason == page.reason) {
            return Ok(false);
        }
        state.pages.push(page.clone());
        Ok(true)
    }

    async fn find_for_update(&self, id: PageId) -> Result<Option<Page>, CoreError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .pages
            .iter()
            .find(|p| p.id == id)
            .cloned())
    }

    async fn find_open_for_update(&self, reason: PageReason) -> Result<Option<Page>, CoreError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .pages
            .iter()
            .find(|p| p.reason == reason && !p.is_acknowledged())
            .cloned())
    }

    async fn save(&self, page: &Page) -> Result<(), CoreError> {
        let mut state = self.0.lock().unwrap();
        let slot = state.pages.iter_mut().find(|p| p.id == page.id).unwrap();
        *slot = page.clone();
        Ok(())
    }

    async fn unpaged(&self, _: DateTime<Utc>, _: usize) -> Result<Unpaged, CoreError> {
        let state = self.0.lock().unwrap();
        let has_page = |reason: PageReason| state.pages.iter().any(|p| p.reason == reason);
        Ok(Unpaged {
            incidents: state
                .candidates
                .incidents
                .iter()
                .filter(|id| !has_page(PageReason::Incident(**id)))
                .copied()
                .collect(),
            signals: state
                .candidates
                .signals
                .iter()
                .filter(|id| !has_page(PageReason::Signal(**id)))
                .copied()
                .collect(),
        })
    }

    async fn due(&self, now: DateTime<Utc>, _: usize) -> Result<Vec<PageId>, CoreError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .pages
            .iter()
            .filter(|p| p.is_due(now))
            .map(|p| p.id)
            .collect())
    }

    async fn settled(&self, _: usize) -> Result<Vec<PageId>, CoreError> {
        Ok(self.0.lock().unwrap().settled.clone())
    }

    async fn quiet_sev3(
        &self,
        _: DateTime<Utc>,
        _: DateTime<Utc>,
        _: usize,
    ) -> Result<Vec<IncidentId>, CoreError> {
        Ok(self.0.lock().unwrap().quiet.clone())
    }

    async fn last_handover(&self) -> Result<Option<AnnouncedShift>, CoreError> {
        Ok(self.0.lock().unwrap().handover.clone())
    }

    async fn save_handover(
        &self,
        shift: &AnnouncedShift,
        _: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        self.0.lock().unwrap().handover = Some(shift.clone());
        Ok(())
    }
}

fn incident(severity: Severity, opened_at: DateTime<Utc>) -> Incident {
    NewIncident::new(
        IncidentId(Uuid::new_v4()),
        IncidentTitle::from_str("Panne").unwrap(),
        severity,
        opened_at,
    )
    .into_incident(IncidentNumber(7))
}

fn signal(opened_at: DateTime<Utc>) -> Signal {
    Signal::open(
        SignalId(Uuid::new_v4()),
        SignalKind::DeploymentUnreachable,
        SignalSubject::Dataplane {
            id: DataPlaneId(Uuid::new_v4()),
        },
        "key".to_string(),
        "unreachable".to_string(),
        opened_at,
    )
}

fn incidents_of(known: Vec<Incident>) -> MockIncidentRepository {
    let mut incidents = MockIncidentRepository::new();
    let found = known.clone();
    incidents.expect_find().returning(move |id| {
        let hit = found.iter().find(|i| i.id == id).cloned();
        Box::pin(async move { Ok(hit) })
    });
    incidents
        .expect_links()
        .returning(|_| Box::pin(async { Ok(Default::default()) }));
    let resolved: Vec<Incident> = known.iter().filter(|i| i.is_resolved()).cloned().collect();
    incidents.expect_recent_open().returning(move |_| {
        let open = known.clone();
        Box::pin(async move { Ok(open) })
    });
    incidents.expect_postmortems_due().returning(move |_, _| {
        let due = resolved.clone();
        Box::pin(async move { Ok(due) })
    });
    incidents
}

fn signals_of(known: Vec<Signal>) -> MockSignalRepository {
    let mut signals = MockSignalRepository::new();
    let found = known.clone();
    signals.expect_get().returning(move |id| {
        let hit = found.iter().find(|s| s.id == id).cloned();
        Box::pin(async move { Ok(hit) })
    });
    signals.expect_list_open().returning(move |_, _, _, _| {
        let open = known.clone();
        Box::pin(async move {
            Ok(SignalListPage {
                signals: open,
                next_cursor: None,
            })
        })
    });
    signals
}

struct World {
    pages: Pages,
    feed: Feed,
    schedule: Schedule,
    incidents: Vec<Incident>,
    signals: Vec<Signal>,
}

impl World {
    fn new(incidents: Vec<Incident>, signals: Vec<Signal>) -> Self {
        let world = Self {
            pages: Pages::default(),
            feed: Feed::default(),
            schedule: Schedule::with_rotation(),
            incidents,
            signals,
        };
        world.pages.candidates(
            world.incidents.iter().map(|i| i.id).collect(),
            world.signals.iter().map(|s| s.id).collect(),
        );
        world
    }

    fn service(
        &self,
    ) -> PagingServiceImpl<
        Pages,
        Schedule,
        MockIncidentRepository,
        MockSignalRepository,
        Feed,
        Allowing,
    > {
        PagingServiceImpl::new(
            self.pages.clone(),
            self.schedule.clone(),
            incidents_of(self.incidents.clone()),
            signals_of(self.signals.clone()),
            self.feed.clone(),
            Allowing,
        )
    }

    async fn tick(&self, at: &str) -> crate::oncall::paging::TickReport {
        tick(&self.service(), utc(at)).await.unwrap()
    }
}

const T0: &str = "2027-03-02T10:00:00Z";

fn level_of(feed: &Feed) -> u64 {
    feed.last(OncallEventKind::OncallPage)["page"]["level"]
        .as_u64()
        .unwrap()
}

#[tokio::test]
async fn a_sev1_incident_escalates_every_five_minutes() {
    let world = World::new(vec![incident(Severity::Sev1, utc(T0))], vec![]);

    let first = world.tick(T0).await;
    assert_eq!(first.opened, 1);
    assert_eq!(level_of(&world.feed), 1);
    assert_eq!(world.pages.page(0).targets, vec![sub("alice")]);

    assert_eq!(world.tick("2027-03-02T10:04:59Z").await.escalated, 0);

    assert_eq!(world.tick("2027-03-02T10:05:00Z").await.escalated, 1);
    assert_eq!(level_of(&world.feed), 2);
    assert_eq!(world.pages.page(0).targets, vec![sub("alice"), sub("bob")]);

    assert_eq!(world.tick("2027-03-02T10:09:59Z").await.escalated, 0);
    assert_eq!(world.tick("2027-03-02T10:10:00Z").await.escalated, 1);
    assert_eq!(level_of(&world.feed), 3);
    let last = world.feed.last(OncallEventKind::OncallPage);
    assert_eq!(last["page"]["escalate"], true);

    assert_eq!(world.tick("2027-03-02T11:00:00Z").await.escalated, 0);
    assert_eq!(world.feed.count(OncallEventKind::OncallPage), 3);
}

#[tokio::test]
async fn a_sev2_incident_escalates_every_fifteen_minutes() {
    let world = World::new(vec![incident(Severity::Sev2, utc(T0))], vec![]);
    world.tick(T0).await;

    assert_eq!(world.tick("2027-03-02T10:14:59Z").await.escalated, 0);
    assert_eq!(world.tick("2027-03-02T10:15:00Z").await.escalated, 1);
    assert_eq!(world.tick("2027-03-02T10:29:59Z").await.escalated, 0);
    assert_eq!(world.tick("2027-03-02T10:30:00Z").await.escalated, 1);
    assert_eq!(level_of(&world.feed), 3);
}

#[tokio::test]
async fn a_signal_escalates_every_fifteen_minutes() {
    let world = World::new(vec![], vec![signal(utc(T0))]);
    world.tick(T0).await;

    assert_eq!(world.tick("2027-03-02T10:14:59Z").await.escalated, 0);
    assert_eq!(world.tick("2027-03-02T10:15:00Z").await.escalated, 1);
    assert_eq!(world.tick("2027-03-02T10:30:00Z").await.escalated, 1);
    let last = world.feed.last(OncallEventKind::OncallPage);
    assert!(last["page"]["reason"]["signal"]["signal"].is_object());
}

#[tokio::test]
async fn a_signal_of_a_kind_that_does_not_page_is_left_to_the_handover() {
    let mut quiet = signal(utc(T0));
    quiet.kind = SignalKind::BackupMissing;
    let world = World::new(vec![], vec![quiet]);

    assert_eq!(world.tick(T0).await.opened, 0);
    assert_eq!(world.pages.len(), 0);
    assert_eq!(world.feed.count(OncallEventKind::OncallPage), 0);
}

#[tokio::test]
async fn a_sev3_incident_is_paged_once_by_day_and_never_escalates() {
    let world = World::new(
        vec![incident(Severity::Sev3, utc("2027-03-02T20:59:00Z"))],
        vec![],
    );

    assert_eq!(world.tick("2027-03-02T20:59:00Z").await.opened, 1);
    assert_eq!(world.tick("2027-03-03T08:00:00Z").await.escalated, 0);
    assert_eq!(world.feed.count(OncallEventKind::OncallPage), 1);
    assert_eq!(world.pages.page(0).escalate_at, None);
}

#[tokio::test]
async fn a_sev3_incident_opened_at_night_is_never_paged() {
    for opened in ["2027-03-02T21:00:00Z", "2027-03-03T06:59:00Z"] {
        let world = World::new(vec![incident(Severity::Sev3, utc(opened))], vec![]);

        assert_eq!(world.tick(opened).await.opened, 0);
        assert_eq!(world.tick("2027-03-03T12:00:00Z").await.opened, 0);
        assert_eq!(world.pages.len(), 0);
    }
}

#[tokio::test]
async fn a_sev3_incident_opened_at_eight_local_is_paged() {
    let opened = "2027-03-03T07:00:00Z";
    let world = World::new(vec![incident(Severity::Sev3, utc(opened))], vec![]);

    assert_eq!(world.tick(opened).await.opened, 1);
}

#[tokio::test]
async fn the_night_follows_the_summer_time_change_when_paging() {
    let by_day = "2027-03-29T19:59:00Z";
    let world = World::new(vec![incident(Severity::Sev3, utc(by_day))], vec![]);
    assert_eq!(world.tick(by_day).await.opened, 1);

    let by_night = "2027-03-29T20:00:00Z";
    let world = World::new(vec![incident(Severity::Sev3, utc(by_night))], vec![]);
    assert_eq!(world.tick(by_night).await.opened, 0);
}

#[tokio::test]
async fn an_acknowledgement_between_two_ticks_stops_the_escalation() {
    let world = World::new(vec![incident(Severity::Sev1, utc(T0))], vec![]);
    world.tick(T0).await;
    let id = world.pages.page(0).id;

    let view = world
        .service()
        .acknowledge(operator("alice"), id, utc("2027-03-02T10:02:00Z"))
        .await
        .unwrap();

    assert!(view.actions.is_empty());
    assert_eq!(world.tick("2027-03-02T10:05:00Z").await.escalated, 0);
    assert_eq!(world.tick("2027-03-02T10:10:00Z").await.escalated, 0);
    assert_eq!(world.feed.count(OncallEventKind::OncallPageAcknowledged), 1);
    assert_eq!(world.pages.page(0).acknowledged_by, Some(sub("alice")));
}

#[tokio::test]
async fn acknowledging_a_page_twice_announces_once() {
    let world = World::new(vec![incident(Severity::Sev1, utc(T0))], vec![]);
    world.tick(T0).await;
    let id = world.pages.page(0).id;

    for _ in 0..2 {
        world
            .service()
            .acknowledge(operator("bob"), id, utc("2027-03-02T10:02:00Z"))
            .await
            .unwrap();
    }

    assert_eq!(world.feed.count(OncallEventKind::OncallPageAcknowledged), 1);
    assert_eq!(world.pages.page(0).acknowledged_by, Some(sub("bob")));
}

#[tokio::test]
async fn an_unknown_page_is_not_found() {
    let world = World::new(vec![], vec![]);

    let refused = world
        .service()
        .acknowledge(operator("alice"), PageId(Uuid::new_v4()), utc(T0))
        .await;

    assert!(matches!(refused, Err(CoreError::ScheduleNotFound { .. })));
}

#[tokio::test]
async fn a_write_on_the_incident_acknowledges_its_page() {
    let incident = incident(Severity::Sev1, utc(T0));
    let world = World::new(vec![incident.clone()], vec![]);
    world.tick(T0).await;
    let view = world.service().incident_view(incident).await.unwrap();

    world
        .service()
        .acknowledge_incident(&operator("carol"), &view, utc("2027-03-02T10:01:00Z"))
        .await
        .unwrap();

    assert_eq!(world.pages.page(0).acknowledged_by, Some(sub("carol")));
    assert_eq!(world.tick("2027-03-02T10:05:00Z").await.escalated, 0);
    assert_eq!(world.feed.count(OncallEventKind::OncallPageAcknowledged), 1);
}

#[tokio::test]
async fn attaching_a_signal_acknowledges_its_page() {
    let signal = signal(utc(T0));
    let id = signal.id;
    let world = World::new(vec![], vec![signal]);
    world.tick(T0).await;

    world
        .service()
        .acknowledge_signal(&operator("bob"), id, utc("2027-03-02T10:01:00Z"))
        .await
        .unwrap();

    assert!(world.pages.page(0).is_acknowledged());
}

#[tokio::test]
async fn a_settled_page_is_acknowledged_without_a_person() {
    let world = World::new(vec![], vec![signal(utc(T0))]);
    world.tick(T0).await;
    let id = world.pages.page(0).id;
    world.pages.0.lock().unwrap().settled = vec![id];

    let report = world.tick("2027-03-02T10:01:00Z").await;

    assert_eq!(report.settled, 1);
    assert_eq!(world.pages.page(0).acknowledged_by, None);
    assert!(world.pages.page(0).is_acknowledged());
    assert_eq!(world.feed.count(OncallEventKind::OncallPageAcknowledged), 1);
}

#[tokio::test]
async fn without_a_rotation_nobody_is_paged() {
    let world = World::new(
        vec![incident(Severity::Sev1, utc(T0))],
        vec![signal(utc(T0))],
    );
    *world.schedule.0.lock().unwrap() = None;

    let report = world.tick(T0).await;

    assert!(!report.rotation_saved);
    assert_eq!(report.opened, 0);
    assert_eq!(world.pages.len(), 0);
    assert!(world.feed.kinds().is_empty());
}

#[tokio::test]
async fn a_page_names_its_targets_with_their_discord_account() {
    let world = World::new(vec![incident(Severity::Sev1, utc(T0))], vec![]);
    world.tick(T0).await;

    let page = world.feed.last(OncallEventKind::OncallPage);

    assert_eq!(page["page"]["targets"][0]["subject"], "alice");
    assert_eq!(page["page"]["targets"][0]["discord_user_id"], "1001");
    assert_eq!(page["page"]["actions"][0]["id"], "oncall.page_ack");
    assert_eq!(page["page"]["escalate"], false);
}

#[tokio::test]
async fn a_page_is_written_once_per_reason() {
    let world = World::new(vec![incident(Severity::Sev1, utc(T0))], vec![]);

    world.tick(T0).await;
    world.tick("2027-03-02T10:00:30Z").await;

    assert_eq!(world.pages.len(), 1);
}

#[tokio::test]
async fn the_handover_is_announced_once_across_two_ticks() {
    let world = World::new(vec![], vec![]);

    assert!(world.tick(T0).await.handover);
    assert!(!world.tick("2027-03-02T10:00:30Z").await.handover);

    assert_eq!(world.feed.count(OncallEventKind::OncallShiftStarted), 1);
    let started = world.feed.last(OncallEventKind::OncallShiftStarted);
    assert_eq!(started["now"]["primary"]["subject"], "alice");
    assert!(started.get("previous").is_none());
}

#[tokio::test]
async fn a_restart_does_not_announce_the_handover_again() {
    let world = World::new(vec![], vec![]);
    world.tick(T0).await;

    let restarted = World {
        pages: world.pages.clone(),
        feed: world.feed.clone(),
        schedule: world.schedule.clone(),
        incidents: vec![],
        signals: vec![],
    };

    assert!(!restarted.tick("2027-03-02T12:00:00Z").await.handover);
    assert_eq!(world.feed.count(OncallEventKind::OncallShiftStarted), 1);
}

#[tokio::test]
async fn the_next_shift_is_announced_with_the_previous_one() {
    let waiting = incident(Severity::Sev2, utc(T0));
    let world = World::new(vec![waiting], vec![signal(utc(T0))]);
    world.tick(T0).await;

    assert!(!world.tick("2027-03-08T08:59:00Z").await.handover);
    assert!(world.tick("2027-03-08T09:00:00Z").await.handover);

    let started = world.feed.last(OncallEventKind::OncallShiftStarted);
    assert_eq!(started["now"]["primary"]["subject"], "bob");
    assert_eq!(started["previous"]["primary"]["subject"], "alice");
    assert_eq!(started["open_incidents"].as_array().unwrap().len(), 1);
    assert_eq!(started["open_signals"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn the_handover_lists_the_sev3_incidents_kept_quiet_at_night() {
    let quiet = incident(Severity::Sev3, utc("2027-03-07T22:30:00Z"));
    let world = World::new(vec![quiet.clone()], vec![]);
    world.pages.0.lock().unwrap().quiet = vec![quiet.id];

    world.tick("2027-03-08T09:00:00Z").await;

    let started = world.feed.last(OncallEventKind::OncallShiftStarted);
    assert_eq!(started["quiet_sev3"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn the_handover_lists_the_postmortems_still_due() {
    let mut done = incident(Severity::Sev1, utc("2027-03-01T10:00:00Z"));
    done.resolve(
        IncidentText::from_str("fixed").unwrap(),
        utc("2027-03-01T11:00:00Z"),
    )
    .unwrap();
    let world = World::new(vec![done], vec![]);

    world.tick("2027-03-08T09:00:00Z").await;

    let started = world.feed.last(OncallEventKind::OncallShiftStarted);
    assert_eq!(started["postmortems_due"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn an_incident_that_someone_took_is_not_paged() {
    let mut taken = incident(Severity::Sev1, utc(T0));
    taken.take(sub("bob"), utc(T0)).unwrap();
    let world = World::new(vec![taken], vec![]);

    assert_eq!(world.tick(T0).await.opened, 0);
}
