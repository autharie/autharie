use autharie_auth::Identity;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::json;
use std::str::FromStr;

use crate::{
    CoreError,
    audit::{
        AuditChange,
        fleet::{
            FleetAuditAction, FleetAuditEntry, FleetAuditEntryId, FleetTarget,
            ports::FleetAuditRepository, service::fleet_actor,
        },
    },
    generate_uuid_v7,
    oncall::{
        actions::OPTION_LIMIT,
        events::OncallEventKind,
        feed::{OncallEventRepository, SignalView, require_feed_reader},
        links::OperatorSubject,
    },
    platform::{PlatformRight, ports::PlatformPolicy},
    signals::{Signal, SignalId, SignalSubject, ports::SignalRepository},
};

use super::{
    DiscordRefs, Incident, IncidentDetail, IncidentId, IncidentText, IncidentTitle, IncidentView,
    NewIncident, NoteSource, Severity, TimelineEntry, TimelineKind,
    actions::signal_actions,
    ports::{IncidentFilter, IncidentRepository},
    postmortem::{Postmortem, PostmortemUrl, postmortem_of},
    refused,
};

#[derive(Debug, Clone, PartialEq)]
pub struct OpenIncident {
    pub title: IncidentTitle,
    pub severity: Severity,
    pub description: Option<IncidentText>,
    pub subject: Option<SignalSubject>,
    pub signals: Vec<SignalId>,
    pub follows: Option<IncidentId>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IncidentViewPage {
    pub incidents: Vec<IncidentView>,
    pub next_cursor: Option<String>,
}

struct Outcome {
    kind: OncallEventKind,
    action: FleetAuditAction,
    change: Option<AuditChange>,
    severity: Option<(Severity, Severity)>,
}

impl Outcome {
    fn new(kind: OncallEventKind, action: FleetAuditAction) -> Self {
        Self {
            kind,
            action,
            change: None,
            severity: None,
        }
    }

    fn changing(self, change: Option<AuditChange>) -> Self {
        Self { change, ..self }
    }

    fn with_severity(self, before: Severity, after: Severity) -> Self {
        Self {
            severity: Some((before, after)),
            ..self
        }
    }
}

#[derive(Serialize)]
struct EventData<'a> {
    incident: &'a IncidentView,
    entry: &'a TimelineEntry,
    #[serde(skip_serializing_if = "Option::is_none")]
    before: Option<Severity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    after: Option<Severity>,
}

async fn announce<E: OncallEventRepository>(
    events: &E,
    kind: OncallEventKind,
    data: EventData<'_>,
    at: DateTime<Utc>,
) -> Result<(), CoreError> {
    let data = serde_json::to_value(data)
        .map_err(|e| CoreError::InternalError(format!("incident event payload: {e}")))?;
    events.append(kind, data, at).await.map(drop)
}

pub async fn announce_all_signals_closed<I: IncidentRepository, E: OncallEventRepository>(
    incidents: &I,
    events: &E,
    closed: Option<&Signal>,
    at: DateTime<Utc>,
) -> Result<(), CoreError> {
    let Some(signal) = closed else {
        return Ok(());
    };
    for incident in incidents.with_all_signals_closed(signal.id).await? {
        let entry = TimelineEntry::record(
            incident.id,
            at,
            None,
            TimelineKind::AllSignalsClosed,
            "Tous les signals rattachés sont fermés".to_string(),
        );
        incidents.append_timeline(&entry).await?;
        let links = incidents.links(incident.id).await?;
        let view = IncidentView::of(incident, links)?;
        let data = EventData {
            incident: &view,
            entry: &entry,
            before: None,
            after: None,
        };
        announce(events, OncallEventKind::IncidentAllSignalsClosed, data, at).await?;
    }
    Ok(())
}

fn actor_of(identity: &Identity) -> Result<OperatorSubject, CoreError> {
    OperatorSubject::from_str(identity.id()).map_err(|_| CoreError::PermissionDenied {
        reason: "only an operator can act on an incident".to_string(),
    })
}

fn state_change(
    before: serde_json::Value,
    after: serde_json::Value,
) -> Result<Option<AuditChange>, CoreError> {
    AuditChange::new(before, after).map(Some)
}

pub struct IncidentServiceImpl<I, S, E, A, P>
where
    I: IncidentRepository,
    S: SignalRepository,
    E: OncallEventRepository,
    A: FleetAuditRepository,
    P: PlatformPolicy,
{
    incidents: I,
    signals: S,
    events: E,
    audit: A,
    policy: P,
}

impl<I, S, E, A, P> IncidentServiceImpl<I, S, E, A, P>
where
    I: IncidentRepository,
    S: SignalRepository,
    E: OncallEventRepository,
    A: FleetAuditRepository,
    P: PlatformPolicy,
{
    pub fn new(incidents: I, signals: S, events: E, audit: A, policy: P) -> Self {
        Self {
            incidents,
            signals,
            events,
            audit,
            policy,
        }
    }

    async fn writer(&self, identity: &Identity) -> Result<OperatorSubject, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;
        actor_of(identity)
    }

    async fn view(&self, incident: Incident) -> Result<IncidentView, CoreError> {
        let links = self.incidents.links(incident.id).await?;
        IncidentView::of(incident, links)
    }

    async fn locked(&self, id: IncidentId) -> Result<Incident, CoreError> {
        self.incidents
            .find_for_update(id)
            .await?
            .ok_or(CoreError::IncidentNotFound)
    }

    async fn attachable(&self, id: SignalId) -> Result<Signal, CoreError> {
        let signal = self
            .signals
            .get(id)
            .await?
            .ok_or(CoreError::SignalNotFound)?;
        if signal.closed_at.is_some() {
            return Err(refused("a closed signal cannot be attached to an incident"));
        }
        Ok(signal)
    }

    async fn record(
        &self,
        identity: &Identity,
        action: FleetAuditAction,
        id: IncidentId,
        change: Option<AuditChange>,
        at: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        self.audit
            .append(FleetAuditEntry::record(
                FleetAuditEntryId(generate_uuid_v7()),
                fleet_actor(identity),
                action,
                FleetTarget::Incident { id },
                change,
                at,
            ))
            .await
    }

    async fn commit(
        &self,
        identity: &Identity,
        incident: Incident,
        entry: TimelineEntry,
        outcome: Outcome,
    ) -> Result<IncidentView, CoreError> {
        let at = entry.at;
        self.incidents.append_timeline(&entry).await?;
        let id = incident.id;
        let view = self.view(incident).await?;
        let data = EventData {
            incident: &view,
            entry: &entry,
            before: outcome.severity.map(|(before, _)| before),
            after: outcome.severity.map(|(_, after)| after),
        };
        announce(&self.events, outcome.kind, data, at).await?;
        self.record(identity, outcome.action, id, outcome.change, at)
            .await?;
        Ok(view)
    }

    pub async fn open_incident(
        &self,
        identity: Identity,
        command: OpenIncident,
        now: DateTime<Utc>,
    ) -> Result<IncidentView, CoreError> {
        let actor = self.writer(&identity).await?;

        let mut new = NewIncident::new(
            IncidentId(generate_uuid_v7()),
            command.title,
            command.severity,
            now,
        )
        .described(command.description)
        .about(command.subject);

        for signal in &command.signals {
            self.attachable(*signal).await?;
        }
        new = new.attaching(command.signals);

        let mut text = format!("Incident ouvert en {}", new.severity.code());
        if let Some(previous) = command.follows {
            let previous = self
                .incidents
                .find(previous)
                .await?
                .ok_or(CoreError::IncidentNotFound)?;
            new = new.following(&previous)?;
            text = format!("{text}, rechute de {}", previous.number);
        }

        let number = self.incidents.insert(&new).await?;
        let incident = new.into_incident(number);
        let entry =
            TimelineEntry::record(incident.id, now, Some(actor), TimelineKind::Opened, text);

        let outcome = Outcome::new(
            OncallEventKind::IncidentOpened,
            FleetAuditAction::IncidentOpened,
        );
        self.commit(&identity, incident, entry, outcome).await
    }

    pub async fn open_from_signal(
        &self,
        identity: Identity,
        signal: SignalId,
        title: IncidentTitle,
        severity: Severity,
        now: DateTime<Utc>,
    ) -> Result<IncidentView, CoreError> {
        let signal = self.attachable(signal).await?;

        self.open_incident(
            identity,
            OpenIncident {
                title,
                severity,
                description: None,
                subject: Some(signal.subject),
                signals: vec![signal.id],
                follows: None,
            },
            now,
        )
        .await
    }

    pub async fn take(
        &self,
        identity: Identity,
        id: IncidentId,
        now: DateTime<Utc>,
    ) -> Result<IncidentView, CoreError> {
        let actor = self.writer(&identity).await?;
        let mut incident = self.locked(id).await?;
        let previous = incident.responsible.clone();

        incident.take(actor.clone(), now)?;
        self.incidents.save(&incident).await?;

        let change = state_change(
            json!({ "responsible": previous.as_ref().map(OperatorSubject::as_str) }),
            json!({ "responsible": actor.as_str() }),
        )?;
        let entry = TimelineEntry::record(
            id,
            now,
            Some(actor),
            TimelineKind::Taken,
            "Pris en charge".to_string(),
        );

        let outcome = Outcome::new(
            OncallEventKind::IncidentTaken,
            FleetAuditAction::IncidentTaken,
        )
        .changing(change);
        self.commit(&identity, incident, entry, outcome).await
    }

    pub async fn change_severity(
        &self,
        identity: Identity,
        id: IncidentId,
        severity: Severity,
        now: DateTime<Utc>,
    ) -> Result<IncidentView, CoreError> {
        let actor = self.writer(&identity).await?;
        let mut incident = self.locked(id).await?;

        let before = incident.change_severity(severity)?;
        self.incidents.save(&incident).await?;

        let change = state_change(
            json!({ "severity": before.as_str() }),
            json!({ "severity": severity.as_str() }),
        )?;
        let entry = TimelineEntry::record(
            id,
            now,
            Some(actor),
            TimelineKind::SeverityChanged,
            format!("Sévérité : {} → {}", before.code(), severity.code()),
        );

        let outcome = Outcome::new(
            OncallEventKind::IncidentSeverityChanged,
            FleetAuditAction::IncidentSeverityChanged,
        )
        .changing(change)
        .with_severity(before, severity);
        self.commit(&identity, incident, entry, outcome).await
    }

    pub async fn add_note(
        &self,
        identity: Identity,
        id: IncidentId,
        text: IncidentText,
        source: Option<NoteSource>,
        now: DateTime<Utc>,
    ) -> Result<IncidentView, CoreError> {
        let actor = self.writer(&identity).await?;
        let incident = self.locked(id).await?;

        incident.add_note(&text)?;

        let entry = TimelineEntry::record(
            id,
            now,
            Some(actor),
            TimelineKind::Note,
            text.as_str().to_string(),
        )
        .copied_from(source);

        let outcome = Outcome::new(
            OncallEventKind::IncidentNoteAdded,
            FleetAuditAction::IncidentNoteAdded,
        );
        self.commit(&identity, incident, entry, outcome).await
    }

    pub async fn attach_signal(
        &self,
        identity: Identity,
        id: IncidentId,
        signal: SignalId,
        now: DateTime<Utc>,
    ) -> Result<IncidentView, CoreError> {
        let actor = self.writer(&identity).await?;
        let signal = self.attachable(signal).await?;
        let mut incident = self.locked(id).await?;

        if !incident.attach_signal(signal.id)? {
            return self.view(incident).await;
        }
        self.incidents.attach_signal(id, signal.id, now).await?;

        let entry = TimelineEntry::record(
            id,
            now,
            Some(actor),
            TimelineKind::SignalAttached,
            format!("Signal rattaché : {} — {}", signal.kind, signal.message),
        );

        let outcome = Outcome::new(
            OncallEventKind::IncidentSignalAttached,
            FleetAuditAction::IncidentSignalAttached,
        );
        self.commit(&identity, incident, entry, outcome).await
    }

    pub async fn resolve(
        &self,
        identity: Identity,
        id: IncidentId,
        summary: IncidentText,
        now: DateTime<Utc>,
    ) -> Result<IncidentView, CoreError> {
        let actor = self.writer(&identity).await?;
        let mut incident = self.locked(id).await?;
        let previous = incident.state;

        incident.resolve(summary.clone(), now)?;
        self.incidents.save(&incident).await?;

        let change = state_change(
            json!({ "state": previous.as_str() }),
            json!({ "state": incident.state.as_str(), "resolution": summary.as_str() }),
        )?;
        let entry = TimelineEntry::record(
            id,
            now,
            Some(actor),
            TimelineKind::Resolved,
            format!("Résolu : {summary}"),
        );

        let outcome = Outcome::new(
            OncallEventKind::IncidentResolved,
            FleetAuditAction::IncidentResolved,
        )
        .changing(change);
        self.commit(&identity, incident, entry, outcome).await
    }

    pub async fn postmortem(
        &self,
        identity: Identity,
        id: IncidentId,
    ) -> Result<Postmortem, CoreError> {
        let detail = self.get_incident(identity, id).await?;
        let mut signals = Vec::new();
        for signal in &detail.view.incident.signals {
            signals.extend(self.signals.get(*signal).await?);
        }
        postmortem_of(&detail, &signals)
    }

    pub async fn publish_postmortem(
        &self,
        identity: Identity,
        id: IncidentId,
        url: Option<PostmortemUrl>,
        now: DateTime<Utc>,
    ) -> Result<IncidentView, CoreError> {
        let actor = self.writer(&identity).await?;
        let incident = self.locked(id).await?;
        if !incident.is_resolved() {
            return Err(refused("only a resolved incident has a post-mortem"));
        }

        if !self
            .incidents
            .mark_postmortem_published(id, url.clone(), now)
            .await?
        {
            return self.view(incident).await;
        }

        let text = match &url {
            Some(url) => format!("Post-mortem publié : {url}"),
            None => "Post-mortem publié".to_string(),
        };
        let change = state_change(
            json!({ "postmortem_published": false }),
            json!({
                "postmortem_published": true,
                "url": url.as_ref().map(PostmortemUrl::as_str),
            }),
        )?;
        let entry = TimelineEntry::record(id, now, Some(actor), TimelineKind::Note, text);

        let outcome = Outcome::new(
            OncallEventKind::IncidentNoteAdded,
            FleetAuditAction::IncidentPostmortemPublished,
        )
        .changing(change);
        self.commit(&identity, incident, entry, outcome).await
    }

    pub async fn get_incident(
        &self,
        identity: Identity,
        id: IncidentId,
    ) -> Result<IncidentDetail, CoreError> {
        require_feed_reader(&self.policy, identity).await?;
        let incident = self
            .incidents
            .find(id)
            .await?
            .ok_or(CoreError::IncidentNotFound)?;
        Ok(IncidentDetail {
            view: self.view(incident).await?,
            timeline: self.incidents.timeline(id).await?,
        })
    }

    pub async fn list_incidents(
        &self,
        identity: Identity,
        filter: IncidentFilter,
        limit: usize,
        cursor: Option<String>,
    ) -> Result<IncidentViewPage, CoreError> {
        require_feed_reader(&self.policy, identity).await?;
        let page = self.incidents.list(filter, limit, cursor).await?;
        let mut incidents = Vec::with_capacity(page.incidents.len());
        for incident in page.incidents {
            incidents.push(self.view(incident).await?);
        }
        Ok(IncidentViewPage {
            incidents,
            next_cursor: page.next_cursor,
        })
    }

    pub async fn get_signal(
        &self,
        identity: Identity,
        id: SignalId,
    ) -> Result<SignalView, CoreError> {
        require_feed_reader(&self.policy, identity).await?;
        let signal = self
            .signals
            .get(id)
            .await?
            .ok_or(CoreError::SignalNotFound)?;
        let open = self.incidents.recent_open(OPTION_LIMIT).await?;
        let actions = signal_actions(&signal, &open)?;
        Ok(SignalView { signal, actions })
    }

    pub async fn set_discord_link(
        &self,
        identity: Identity,
        id: IncidentId,
        refs: DiscordRefs,
        now: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        if !identity.is_oncall_bot() {
            self.policy
                .require(identity, PlatformRight::OperateFleet)
                .await?;
        }
        if self.incidents.set_discord_link(id, &refs, now).await? {
            Ok(())
        } else {
            Err(CoreError::IncidentNotFound)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use autharie_auth::{Client, ONCALL_BOT_ROLE, User};
    use chrono::Duration;
    use uuid::Uuid;

    use crate::{
        audit::fleet::fixtures::Recording,
        dataplane::value_objects::DataPlaneId,
        incidents::{IncidentLinks, IncidentNumber, IncidentState, ports::IncidentPage},
        oncall::{
            events::{OncallEvent, OncallEventId},
            feed::ConsumerName,
        },
        platform::PlatformRights,
        signals::{SignalKind, ports::MockSignalRepository},
    };

    use super::*;

    fn at() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-20T14:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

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

    impl Feed {
        fn kinds(&self) -> Vec<OncallEventKind> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .map(|(kind, _)| *kind)
                .collect()
        }

        fn data(&self) -> Vec<serde_json::Value> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .map(|(_, data)| data.clone())
                .collect()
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
    struct Store {
        incidents: Arc<Mutex<Vec<Incident>>>,
        timeline: Arc<Mutex<Vec<TimelineEntry>>>,
        links: Arc<Mutex<Vec<(IncidentId, DiscordRefs)>>>,
        published: Arc<Mutex<Vec<IncidentId>>>,
    }

    impl Store {
        fn holding(incident: Incident) -> Self {
            let store = Self::default();
            store.incidents.lock().unwrap().push(incident);
            store
        }

        fn only(&self) -> Incident {
            self.incidents.lock().unwrap()[0].clone()
        }

        fn entries(&self) -> Vec<TimelineEntry> {
            self.timeline.lock().unwrap().clone()
        }
    }

    impl IncidentRepository for Store {
        async fn insert(&self, incident: &NewIncident) -> Result<IncidentNumber, CoreError> {
            let mut all = self.incidents.lock().unwrap();
            let number = IncidentNumber(all.len() as i64 + 1);
            all.push(incident.clone().into_incident(number));
            Ok(number)
        }

        async fn find(&self, id: IncidentId) -> Result<Option<Incident>, CoreError> {
            Ok(self
                .incidents
                .lock()
                .unwrap()
                .iter()
                .find(|i| i.id == id)
                .cloned())
        }

        async fn find_for_update(&self, id: IncidentId) -> Result<Option<Incident>, CoreError> {
            self.find(id).await
        }

        async fn save(&self, incident: &Incident) -> Result<(), CoreError> {
            let mut all = self.incidents.lock().unwrap();
            if let Some(stored) = all.iter_mut().find(|i| i.id == incident.id) {
                *stored = incident.clone();
            }
            Ok(())
        }

        async fn attach_signal(
            &self,
            id: IncidentId,
            signal: SignalId,
            _: DateTime<Utc>,
        ) -> Result<(), CoreError> {
            let mut all = self.incidents.lock().unwrap();
            if let Some(stored) = all.iter_mut().find(|i| i.id == id)
                && !stored.signals.contains(&signal)
            {
                stored.signals.push(signal);
            }
            Ok(())
        }

        async fn recent_open(&self, limit: usize) -> Result<Vec<Incident>, CoreError> {
            Ok(self
                .incidents
                .lock()
                .unwrap()
                .iter()
                .filter(|i| !i.is_resolved())
                .take(limit)
                .cloned()
                .collect())
        }

        async fn list(
            &self,
            _: IncidentFilter,
            _: usize,
            _: Option<String>,
        ) -> Result<IncidentPage, CoreError> {
            Ok(IncidentPage {
                incidents: self.incidents.lock().unwrap().clone(),
                next_cursor: None,
            })
        }

        async fn append_timeline(&self, entry: &TimelineEntry) -> Result<(), CoreError> {
            self.timeline.lock().unwrap().push(entry.clone());
            Ok(())
        }

        async fn timeline(&self, id: IncidentId) -> Result<Vec<TimelineEntry>, CoreError> {
            Ok(self
                .timeline
                .lock()
                .unwrap()
                .iter()
                .filter(|e| e.incident_id == id)
                .cloned()
                .collect())
        }

        async fn with_all_signals_closed(
            &self,
            closed: SignalId,
        ) -> Result<Vec<Incident>, CoreError> {
            Ok(self
                .incidents
                .lock()
                .unwrap()
                .iter()
                .filter(|i| !i.is_resolved() && i.signals.contains(&closed))
                .cloned()
                .collect())
        }

        async fn links(&self, id: IncidentId) -> Result<IncidentLinks, CoreError> {
            let discord = self
                .links
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find(|(linked, _)| *linked == id)
                .map(|(_, refs)| refs.clone());
            Ok(IncidentLinks { discord })
        }

        async fn mark_postmortem_published(
            &self,
            id: IncidentId,
            _: Option<PostmortemUrl>,
            _: DateTime<Utc>,
        ) -> Result<bool, CoreError> {
            let mut published = self.published.lock().unwrap();
            if published.contains(&id) {
                return Ok(false);
            }
            published.push(id);
            Ok(true)
        }

        async fn postmortems_due(
            &self,
            _: DateTime<Utc>,
            _: usize,
        ) -> Result<Vec<Incident>, CoreError> {
            Ok(Vec::new())
        }

        async fn set_discord_link(
            &self,
            id: IncidentId,
            refs: &DiscordRefs,
            _: DateTime<Utc>,
        ) -> Result<bool, CoreError> {
            let known = self.incidents.lock().unwrap().iter().any(|i| i.id == id);
            if known {
                self.links.lock().unwrap().push((id, refs.clone()));
            }
            Ok(known)
        }
    }

    fn operator(id: &str) -> Identity {
        Identity::User(User {
            scopes: Vec::new(),
            act: Some(autharie_auth::Actor {
                sub: None,
                client_id: Some("autharie-oncall-bot".to_string()),
            }),
            id: id.to_string(),
            username: "discord:42".to_string(),
            email: None,
            name: None,
            roles: vec![],
        })
    }

    fn bot() -> Identity {
        Identity::Client(Client {
            id: "bot".to_string(),
            client_id: "autharie-oncall-bot".to_string(),
            roles: vec![ONCALL_BOT_ROLE.to_string()],
            scopes: Vec::new(),
            act: None,
        })
    }

    fn open_signal() -> Signal {
        Signal::open(
            SignalId(Uuid::new_v4()),
            SignalKind::DataplaneHeartbeatStale,
            SignalSubject::Dataplane {
                id: DataPlaneId(Uuid::new_v4()),
            },
            "key".to_string(),
            "stale".to_string(),
            at(),
        )
    }

    fn signals_knowing(signal: Option<Signal>) -> MockSignalRepository {
        let mut signals = MockSignalRepository::new();
        signals.expect_get().returning(move |_| {
            let found = signal.clone();
            Box::pin(async move { Ok(found) })
        });
        signals
    }

    fn title() -> IncidentTitle {
        IncidentTitle::from_str("Heartbeat lost").unwrap()
    }

    fn text(raw: &str) -> IncidentText {
        IncidentText::from_str(raw).unwrap()
    }

    fn stored_open() -> Incident {
        NewIncident::new(IncidentId(Uuid::new_v4()), title(), Severity::Sev2, at())
            .into_incident(IncidentNumber(1))
    }

    fn build(
        store: Store,
        signals: MockSignalRepository,
    ) -> (
        IncidentServiceImpl<Store, MockSignalRepository, Feed, Recording, Allowing>,
        Store,
        Feed,
        Recording,
    ) {
        let feed = Feed::default();
        let audit = Recording::new();
        (
            IncidentServiceImpl::new(
                store.clone(),
                signals,
                feed.clone(),
                audit.clone(),
                Allowing,
            ),
            store,
            feed,
            audit,
        )
    }

    fn command() -> OpenIncident {
        OpenIncident {
            title: title(),
            severity: Severity::Sev1,
            description: None,
            subject: None,
            signals: Vec::new(),
            follows: None,
        }
    }

    #[tokio::test]
    async fn opening_writes_the_incident_one_timeline_entry_one_event_and_one_audit_entry() {
        let (service, store, feed, audit) = build(Store::default(), signals_knowing(None));

        let view = service
            .open_incident(operator("alice"), command(), at())
            .await
            .unwrap();

        assert_eq!(view.incident.number, IncidentNumber(1));
        assert_eq!(view.actions.len(), 4);
        assert_eq!(store.entries().len(), 1);
        assert_eq!(store.entries()[0].kind, TimelineKind::Opened);
        assert_eq!(feed.kinds(), [OncallEventKind::IncidentOpened]);
        let data = &feed.data()[0];
        assert_eq!(data["incident"]["incident"]["title"], "Heartbeat lost");
        assert_eq!(data["entry"]["kind"], "opened");
        let entry = audit.only();
        assert_eq!(entry.action, FleetAuditAction::IncidentOpened);
        assert_eq!(
            entry.target,
            FleetTarget::Incident {
                id: view.incident.id
            }
        );
    }

    #[tokio::test]
    async fn the_audit_names_the_operator_and_the_bot_as_the_agent() {
        let (service, _, _, audit) = build(Store::default(), signals_knowing(None));

        service
            .open_incident(operator("alice"), command(), at())
            .await
            .unwrap();

        assert_eq!(
            audit.only().actor,
            crate::audit::fleet::FleetActor::Operator {
                subject: "alice".to_string(),
                agent: Some("autharie-oncall-bot".to_string())
            }
        );
    }

    #[tokio::test]
    async fn a_caller_without_the_right_changes_nothing() {
        let store = Store::default();
        let feed = Feed::default();
        let audit = Recording::new();
        let service = IncidentServiceImpl::new(
            store.clone(),
            signals_knowing(None),
            feed.clone(),
            audit.clone(),
            Denying,
        );

        let result = service
            .open_incident(operator("alice"), command(), at())
            .await;

        assert!(matches!(result, Err(CoreError::PermissionDenied { .. })));
        assert!(store.incidents.lock().unwrap().is_empty());
        assert!(feed.kinds().is_empty());
        assert!(audit.entries().is_empty());
    }

    #[tokio::test]
    async fn opening_with_a_signal_attaches_it_and_refuses_a_closed_or_unknown_one() {
        let signal = open_signal();
        let (service, store, _, _) = build(Store::default(), signals_knowing(Some(signal.clone())));
        let mut with_signal = command();
        with_signal.signals = vec![signal.id];

        service
            .open_incident(operator("alice"), with_signal.clone(), at())
            .await
            .unwrap();
        assert_eq!(store.only().signals, [signal.id]);

        let (service, store, feed, _) = service_with_closed(&signal);
        let result = service
            .open_incident(operator("alice"), with_signal.clone(), at())
            .await;
        assert!(matches!(result, Err(CoreError::IncidentRefused { .. })));
        assert!(store.incidents.lock().unwrap().is_empty());
        assert!(feed.kinds().is_empty());

        let (service, _, _, _) = build(Store::default(), signals_knowing(None));
        let result = service
            .open_incident(operator("alice"), with_signal, at())
            .await;
        assert!(matches!(result, Err(CoreError::SignalNotFound)));
    }

    fn service_with_closed(
        signal: &Signal,
    ) -> (
        IncidentServiceImpl<Store, MockSignalRepository, Feed, Recording, Allowing>,
        Store,
        Feed,
        Recording,
    ) {
        let mut closed = signal.clone();
        closed.closed_at = Some(at());
        build(Store::default(), signals_knowing(Some(closed)))
    }

    #[tokio::test]
    async fn opening_from_a_signal_takes_its_subject() {
        let signal = open_signal();
        let (service, store, _, _) = build(Store::default(), signals_knowing(Some(signal.clone())));

        service
            .open_from_signal(operator("alice"), signal.id, title(), Severity::Sev2, at())
            .await
            .unwrap();

        let incident = store.only();
        assert_eq!(incident.subject, Some(signal.subject));
        assert_eq!(incident.signals, [signal.id]);
    }

    #[tokio::test]
    async fn a_relapse_must_follow_a_resolved_incident() {
        let open = stored_open();
        let mut done = stored_open();
        done.resolve(text("fixed"), at()).unwrap();
        let store = Store::holding(open.clone());
        store.incidents.lock().unwrap().push(done.clone());
        let (service, store, feed, _) = build(store, signals_knowing(None));

        let mut relapse = command();
        relapse.follows = Some(open.id);
        let refused = service
            .open_incident(operator("alice"), relapse.clone(), at())
            .await;
        assert!(matches!(refused, Err(CoreError::IncidentRefused { .. })));
        assert_eq!(store.incidents.lock().unwrap().len(), 2);
        assert!(feed.kinds().is_empty());

        relapse.follows = Some(done.id);
        let view = service
            .open_incident(operator("alice"), relapse, at())
            .await
            .unwrap();
        assert_eq!(view.incident.follows, Some(done.id));
    }

    #[tokio::test]
    async fn taking_makes_the_caller_the_single_responsible_and_hands_over() {
        let incident = stored_open();
        let id = incident.id;
        let (service, store, feed, audit) = build(Store::holding(incident), signals_knowing(None));

        service.take(operator("alice"), id, at()).await.unwrap();
        service
            .take(operator("bob"), id, at() + Duration::minutes(1))
            .await
            .unwrap();

        let stored = store.only();
        assert_eq!(stored.responsible.unwrap().as_str(), "bob");
        assert_eq!(stored.state, IncidentState::Acknowledged);
        assert_eq!(stored.acknowledged_at, Some(at()));
        assert_eq!(
            feed.kinds(),
            [
                OncallEventKind::IncidentTaken,
                OncallEventKind::IncidentTaken
            ]
        );
        assert_eq!(audit.entries().len(), 2);
        let change = audit.entries()[1].change.clone().unwrap();
        assert_eq!(change.before()["responsible"], "alice");
        assert_eq!(change.after()["responsible"], "bob");
    }

    #[tokio::test]
    async fn a_refused_transition_leaves_no_trace() {
        let mut incident = stored_open();
        incident.resolve(text("fixed"), at()).unwrap();
        let id = incident.id;
        let (service, store, feed, audit) = build(Store::holding(incident), signals_knowing(None));

        let results = [
            service.take(operator("alice"), id, at()).await,
            service
                .change_severity(operator("alice"), id, Severity::Sev1, at())
                .await,
            service
                .add_note(operator("alice"), id, text("late"), None, at())
                .await,
            service
                .resolve(operator("alice"), id, text("again"), at())
                .await,
        ];

        for result in results {
            assert!(matches!(result, Err(CoreError::IncidentRefused { .. })));
        }
        assert!(store.entries().is_empty());
        assert!(feed.kinds().is_empty());
        assert!(audit.entries().is_empty());
        assert_eq!(store.only().state, IncidentState::Resolved);
    }

    fn stored_resolved() -> Incident {
        let mut incident = stored_open();
        incident.resolve(text("restarted"), at()).unwrap();
        incident
    }

    #[tokio::test]
    async fn publishing_a_postmortem_is_written_once_with_its_trail() {
        let incident = stored_resolved();
        let id = incident.id;
        let (service, store, feed, audit) = build(Store::holding(incident), signals_knowing(None));
        let url = PostmortemUrl::from_str("https://wiki.example/pm-1").unwrap();

        service
            .publish_postmortem(operator("alice"), id, Some(url.clone()), at())
            .await
            .unwrap();
        service
            .publish_postmortem(operator("alice"), id, Some(url), at())
            .await
            .unwrap();

        let entries = store.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].text,
            "Post-mortem publié : https://wiki.example/pm-1"
        );
        assert_eq!(feed.kinds(), [OncallEventKind::IncidentNoteAdded]);
        assert_eq!(audit.entries().len(), 1);
        assert_eq!(
            audit.only().action,
            FleetAuditAction::IncidentPostmortemPublished
        );
    }

    #[tokio::test]
    async fn publishing_the_postmortem_of_an_open_incident_is_refused() {
        let incident = stored_open();
        let id = incident.id;
        let (service, store, feed, audit) = build(Store::holding(incident), signals_knowing(None));

        let result = service
            .publish_postmortem(operator("alice"), id, None, at())
            .await;

        assert!(matches!(result, Err(CoreError::IncidentRefused { .. })));
        assert!(store.entries().is_empty());
        assert!(feed.kinds().is_empty());
        assert!(audit.entries().is_empty());
    }

    #[tokio::test]
    async fn the_draft_of_an_open_incident_is_refused_and_a_resolved_one_is_rendered() {
        let open = stored_open();
        let open_id = open.id;
        let (service, _, _, _) = build(Store::holding(open), signals_knowing(None));
        assert!(matches!(
            service.postmortem(operator("alice"), open_id).await,
            Err(CoreError::IncidentRefused { .. })
        ));

        let resolved = stored_resolved();
        let id = resolved.id;
        let (service, _, _, _) = build(Store::holding(resolved), signals_knowing(None));
        let draft = service.postmortem(operator("alice"), id).await.unwrap();
        assert_eq!(draft.filename, "postmortem-1.md");
    }

    #[tokio::test]
    async fn an_unknown_incident_is_not_found() {
        let (service, _, _, _) = build(Store::default(), signals_knowing(None));

        let result = service
            .take(operator("alice"), IncidentId(Uuid::new_v4()), at())
            .await;

        assert!(matches!(result, Err(CoreError::IncidentNotFound)));
    }

    #[tokio::test]
    async fn changing_severity_announces_before_and_after() {
        let incident = stored_open();
        let id = incident.id;
        let (service, store, feed, _) = build(Store::holding(incident), signals_knowing(None));

        service
            .change_severity(operator("alice"), id, Severity::Sev1, at())
            .await
            .unwrap();

        assert_eq!(store.only().severity, Severity::Sev1);
        let data = &feed.data()[0];
        assert_eq!(data["before"], "sev2");
        assert_eq!(data["after"], "sev1");
        assert_eq!(data["entry"]["text"], "Sévérité : SEV2 → SEV1");
    }

    #[tokio::test]
    async fn a_note_copied_from_a_message_keeps_its_source() {
        let incident = stored_open();
        let id = incident.id;
        let (service, store, feed, _) = build(Store::holding(incident), signals_knowing(None));
        let source = NoteSource::new("bob", at()).unwrap();

        service
            .add_note(
                operator("alice"),
                id,
                text("the db is back"),
                Some(source.clone()),
                at(),
            )
            .await
            .unwrap();

        let entries = store.entries();
        assert_eq!(entries[0].kind, TimelineKind::Note);
        assert_eq!(entries[0].text, "the db is back");
        assert_eq!(entries[0].source, Some(source));
        assert_eq!(feed.kinds(), [OncallEventKind::IncidentNoteAdded]);
    }

    #[tokio::test]
    async fn attaching_the_same_signal_twice_writes_once() {
        let signal = open_signal();
        let incident = stored_open();
        let id = incident.id;
        let (service, store, feed, audit) = build(
            Store::holding(incident),
            signals_knowing(Some(signal.clone())),
        );

        service
            .attach_signal(operator("alice"), id, signal.id, at())
            .await
            .unwrap();
        let again = service
            .attach_signal(operator("alice"), id, signal.id, at())
            .await
            .unwrap();

        assert_eq!(again.incident.signals, [signal.id]);
        assert_eq!(store.entries().len(), 1);
        assert_eq!(feed.kinds(), [OncallEventKind::IncidentSignalAttached]);
        assert_eq!(audit.entries().len(), 1);
    }

    #[tokio::test]
    async fn resolving_ends_the_incident_and_offers_nothing() {
        let incident = stored_open();
        let id = incident.id;
        let (service, store, feed, audit) = build(Store::holding(incident), signals_knowing(None));

        let view = service
            .resolve(operator("alice"), id, text("restarted"), at())
            .await
            .unwrap();

        assert!(view.actions.is_empty());
        assert_eq!(store.only().state, IncidentState::Resolved);
        assert_eq!(feed.kinds(), [OncallEventKind::IncidentResolved]);
        assert_eq!(audit.only().action, FleetAuditAction::IncidentResolved);
        assert_eq!(feed.data()[0]["entry"]["text"], "Résolu : restarted");
    }

    #[tokio::test]
    async fn closing_the_last_attached_signal_announces_without_resolving() {
        let signal = open_signal();
        let mut incident = stored_open();
        incident.attach_signal(signal.id).unwrap();
        let store = Store::holding(incident);
        let feed = Feed::default();
        let mut closed = signal.clone();
        closed.closed_at = Some(at());

        announce_all_signals_closed(&store, &feed, Some(&closed), at())
            .await
            .unwrap();

        assert_eq!(feed.kinds(), [OncallEventKind::IncidentAllSignalsClosed]);
        let entries = store.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].kind, TimelineKind::AllSignalsClosed);
        assert!(entries[0].actor.is_none());
        assert_eq!(store.only().state, IncidentState::Open);
        assert_eq!(feed.data()[0]["incident"]["incident"]["state"], "open");
    }

    #[tokio::test]
    async fn closing_nothing_announces_nothing() {
        let store = Store::holding(stored_open());
        let feed = Feed::default();

        announce_all_signals_closed(&store, &feed, None, at())
            .await
            .unwrap();

        assert!(feed.kinds().is_empty());
        assert!(store.entries().is_empty());
    }

    #[tokio::test]
    async fn the_bot_reads_and_links_but_does_not_write() {
        let incident = stored_open();
        let id = incident.id;
        let store = Store::holding(incident);
        let service = IncidentServiceImpl::new(
            store.clone(),
            signals_knowing(None),
            Feed::default(),
            Recording::new(),
            Denying,
        );

        assert!(service.get_incident(bot(), id).await.is_ok());
        assert!(
            service
                .list_incidents(bot(), IncidentFilter::Open, 10, None)
                .await
                .is_ok()
        );
        service
            .set_discord_link(
                bot(),
                id,
                DiscordRefs::new("1", "2", Some("3")).unwrap(),
                at(),
            )
            .await
            .unwrap();
        assert_eq!(store.links.lock().unwrap().len(), 1);

        assert!(matches!(
            service.take(bot(), id, at()).await,
            Err(CoreError::PermissionDenied { .. })
        ));
        assert!(matches!(
            service
                .set_discord_link(
                    operator("alice"),
                    id,
                    DiscordRefs::new("1", "2", None).unwrap(),
                    at()
                )
                .await,
            Err(CoreError::PermissionDenied { .. })
        ));
    }

    #[tokio::test]
    async fn linking_an_unknown_incident_is_not_found_and_writes_no_event() {
        let feed = Feed::default();
        let service = IncidentServiceImpl::new(
            Store::default(),
            signals_knowing(None),
            feed.clone(),
            Recording::new(),
            Allowing,
        );

        let result = service
            .set_discord_link(
                bot(),
                IncidentId(Uuid::new_v4()),
                DiscordRefs::new("1", "2", None).unwrap(),
                at(),
            )
            .await;

        assert!(matches!(result, Err(CoreError::IncidentNotFound)));
        assert!(feed.kinds().is_empty());
    }

    #[tokio::test]
    async fn reading_an_incident_returns_its_timeline() {
        let (service, _, _, _) = build(Store::default(), signals_knowing(None));
        let view = service
            .open_incident(operator("alice"), command(), at())
            .await
            .unwrap();
        service
            .take(operator("alice"), view.incident.id, at())
            .await
            .unwrap();

        let detail = service
            .get_incident(operator("alice"), view.incident.id)
            .await
            .unwrap();

        assert_eq!(detail.timeline.len(), 2);
        let value = serde_json::to_value(&detail).unwrap();
        assert_eq!(value["incident"]["state"], "acknowledged");
        assert_eq!(value["timeline"][1]["kind"], "taken");
    }

    #[tokio::test]
    async fn a_signal_reads_with_the_actions_its_incidents_allow() {
        let signal = open_signal();
        let incident = stored_open();
        let (service, _, _, _) = build(
            Store::holding(incident),
            signals_knowing(Some(signal.clone())),
        );

        let view = service
            .get_signal(operator("alice"), signal.id)
            .await
            .unwrap();

        let ids: Vec<&str> = view.actions.iter().map(|a| a.id()).collect();
        assert_eq!(ids, ["incident.open_from_signal", "incident.attach_signal"]);
    }

    #[test]
    fn a_caller_that_is_not_an_operator_cannot_be_named_on_a_timeline() {
        let anonymous = Identity::Client(Client {
            id: "a client with spaces".to_string(),
            client_id: "x".to_string(),
            roles: vec![],
            scopes: Vec::new(),
            act: None,
        });

        assert!(matches!(
            actor_of(&anonymous),
            Err(CoreError::PermissionDenied { .. })
        ));
    }
}
