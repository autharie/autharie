use std::collections::HashMap;
use std::str::FromStr;

use autharie_auth::Identity;
use chrono::{DateTime, Duration, Utc};
use serde_json::json;

use crate::{
    CoreError, generate_uuid_v7,
    incidents::{
        Incident, IncidentId, IncidentState, IncidentView, actions::signal_actions,
        ports::IncidentRepository,
    },
    oncall::{
        actions::OPTION_LIMIT,
        events::OncallEventKind,
        feed::{OncallEventRepository, SignalView},
        links::OperatorSubject,
        schedule::{Current, OnCallNow, OncallPerson, Roster, Rotation, ports::ScheduleRepository},
    },
    platform::{PlatformRight, ports::PlatformPolicy},
    signals::{Signal, SignalId, ports::SignalRepository},
};

use super::{
    AnnouncedShift, BATCH, LOOKBACK_HOURS, Opening, Page, PageId, PageLevel, PageReason,
    PageReasonView, PageView, PagingPlan, PagingSteps, ShiftStarted, Urgency, night_window,
    not_found_page, opening, page_actions, ports::PageRepository,
};

const POSTMORTEM_WINDOW_DAYS: i64 = 30;

fn actor_of(identity: &Identity) -> Result<OperatorSubject, CoreError> {
    OperatorSubject::from_str(identity.id()).map_err(|_| CoreError::PermissionDenied {
        reason: "only an operator can acknowledge a page".to_string(),
    })
}

fn event_data<T: serde::Serialize>(value: &T, what: &str) -> Result<serde_json::Value, CoreError> {
    serde_json::to_value(value).map_err(|e| CoreError::InternalError(format!("{what}: {e}")))
}

enum Subject {
    Incident(Incident),
    Signal(Signal),
}

impl Subject {
    fn urgency(&self) -> Urgency {
        match self {
            Self::Incident(incident) => Urgency::of_severity(incident.severity),
            Self::Signal(_) => Urgency::of_signal(),
        }
    }
}

struct Directory(HashMap<String, String>);

impl Directory {
    fn person(&self, subject: &OperatorSubject) -> OncallPerson {
        OncallPerson {
            subject: subject.as_str().to_string(),
            discord_user_id: self.0.get(subject.as_str()).cloned(),
        }
    }
}

pub struct PagingServiceImpl<G, S, I, Sg, E, P>
where
    G: PageRepository,
    S: ScheduleRepository,
    I: IncidentRepository,
    Sg: SignalRepository,
    E: OncallEventRepository,
    P: PlatformPolicy,
{
    pages: G,
    schedule: S,
    incidents: I,
    signals: Sg,
    events: E,
    policy: P,
}

impl<G, S, I, Sg, E, P> PagingServiceImpl<G, S, I, Sg, E, P>
where
    G: PageRepository,
    S: ScheduleRepository,
    I: IncidentRepository,
    Sg: SignalRepository,
    E: OncallEventRepository,
    P: PlatformPolicy,
{
    pub fn new(pages: G, schedule: S, incidents: I, signals: Sg, events: E, policy: P) -> Self {
        Self {
            pages,
            schedule,
            incidents,
            signals,
            events,
            policy,
        }
    }

    async fn directory(&self, subjects: Vec<&OperatorSubject>) -> Result<Directory, CoreError> {
        let mut subjects = subjects;
        subjects.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        subjects.dedup();
        let found = self.schedule.discord_ids(&subjects).await?;
        Ok(Directory(
            found
                .into_iter()
                .map(|(subject, chat_user)| (subject.as_str().to_string(), chat_user.to_string()))
                .collect(),
        ))
    }

    async fn current(&self, rotation: &Rotation, at: DateTime<Utc>) -> Result<Current, CoreError> {
        let overrides = self
            .schedule
            .overrides_overlapping(at, at + Duration::seconds(1))
            .await?;
        Roster::new(rotation, &overrides).now(at)
    }

    async fn on_call_now(&self, current: &Current) -> Result<OnCallNow, CoreError> {
        let mut subjects = vec![&current.primary];
        subjects.extend(current.secondary.as_ref());
        let directory = self.directory(subjects).await?;
        Ok(OnCallNow {
            primary: directory.person(&current.primary),
            secondary: current.secondary.as_ref().map(|s| directory.person(s)),
            shift_ends_at: current.shift_ends_at,
        })
    }

    async fn incident_view(&self, incident: Incident) -> Result<IncidentView, CoreError> {
        let links = self.incidents.links(incident.id).await?;
        IncidentView::of(incident, links)
    }

    async fn signal_view(&self, signal: Signal) -> Result<SignalView, CoreError> {
        let open = self.incidents.recent_open(OPTION_LIMIT).await?;
        let actions = signal_actions(&signal, &open)?;
        Ok(SignalView { signal, actions })
    }

    async fn subject(&self, reason: PageReason) -> Result<Subject, CoreError> {
        match reason {
            PageReason::Incident(id) => self
                .incidents
                .find(id)
                .await?
                .map(Subject::Incident)
                .ok_or(CoreError::IncidentNotFound),
            PageReason::Signal(id) => self
                .signals
                .get(id)
                .await?
                .map(Subject::Signal)
                .ok_or(CoreError::SignalNotFound),
        }
    }

    async fn reason_view(&self, subject: Subject) -> Result<PageReasonView, CoreError> {
        match subject {
            Subject::Incident(incident) => self
                .incident_view(incident)
                .await
                .map(PageReasonView::Incident),
            Subject::Signal(signal) => self.signal_view(signal).await.map(PageReasonView::Signal),
        }
    }

    async fn page_view(&self, page: &Page, reason: PageReasonView) -> Result<PageView, CoreError> {
        let directory = self.directory(page.targets.iter().collect()).await?;
        Ok(PageView {
            id: page.id,
            level: page.level.get(),
            reason,
            targets: page
                .targets
                .iter()
                .map(|target| directory.person(target))
                .collect(),
            escalate: page.level == PageLevel::Escalation,
            actions: page_actions(page)?,
        })
    }

    async fn announce_page(
        &self,
        kind: OncallEventKind,
        view: &PageView,
        at: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        self.events
            .append(
                kind,
                json!({ "page": event_data(view, "page payload")? }),
                at,
            )
            .await
            .map(drop)
    }

    async fn acknowledge_page(
        &self,
        mut page: Page,
        by: Option<OperatorSubject>,
        reason: PageReasonView,
        now: DateTime<Utc>,
    ) -> Result<PageView, CoreError> {
        if page.acknowledge(by, now) {
            self.pages.save(&page).await?;
            let view = self.page_view(&page, reason).await?;
            self.announce_page(OncallEventKind::OncallPageAcknowledged, &view, now)
                .await?;
            return Ok(view);
        }
        self.page_view(&page, reason).await
    }

    pub async fn acknowledge(
        &self,
        identity: Identity,
        id: PageId,
        now: DateTime<Utc>,
    ) -> Result<PageView, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;
        let actor = actor_of(&identity)?;
        let page = self
            .pages
            .find_for_update(id)
            .await?
            .ok_or_else(not_found_page)?;
        let reason = self.reason_view(self.subject(page.reason).await?).await?;
        self.acknowledge_page(page, Some(actor), reason, now).await
    }

    pub async fn acknowledge_incident(
        &self,
        identity: &Identity,
        view: &IncidentView,
        now: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        let actor = actor_of(identity)?;
        let reason = PageReason::Incident(view.incident.id);
        let Some(page) = self.pages.find_open_for_update(reason).await? else {
            return Ok(());
        };
        self.acknowledge_page(
            page,
            Some(actor),
            PageReasonView::Incident(view.clone()),
            now,
        )
        .await
        .map(drop)
    }

    pub async fn acknowledge_signal(
        &self,
        identity: &Identity,
        id: SignalId,
        now: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        let actor = actor_of(identity)?;
        let Some(page) = self
            .pages
            .find_open_for_update(PageReason::Signal(id))
            .await?
        else {
            return Ok(());
        };
        let reason = self.reason_view(self.subject(page.reason).await?).await?;
        self.acknowledge_page(page, Some(actor), reason, now)
            .await
            .map(drop)
    }

    async fn waiting_incident(&self, id: IncidentId) -> Result<Option<Incident>, CoreError> {
        Ok(self
            .incidents
            .find(id)
            .await?
            .filter(|incident| incident.state == IncidentState::Open))
    }

    async fn postmortems_due(&self, now: DateTime<Utc>) -> Result<Vec<IncidentView>, CoreError> {
        let since = now - Duration::days(POSTMORTEM_WINDOW_DAYS);
        let mut views = Vec::new();
        for incident in self.incidents.postmortems_due(since, BATCH).await? {
            views.push(self.incident_view(incident).await?);
        }
        Ok(views)
    }

    async fn quiet_incidents(
        &self,
        rotation: &Rotation,
        now: DateTime<Utc>,
    ) -> Result<Vec<IncidentView>, CoreError> {
        let (from, to) = night_window(now, rotation.handover().timezone());
        let mut views = Vec::new();
        for id in self.pages.quiet_sev3(from, to, BATCH).await? {
            if let Some(incident) = self.incidents.find(id).await? {
                views.push(self.incident_view(incident).await?);
            }
        }
        Ok(views)
    }
}

impl<G, S, I, Sg, E, P> PagingSteps for PagingServiceImpl<G, S, I, Sg, E, P>
where
    G: PageRepository,
    S: ScheduleRepository,
    I: IncidentRepository,
    Sg: SignalRepository,
    E: OncallEventRepository,
    P: PlatformPolicy,
{
    async fn plan(&self, now: DateTime<Utc>) -> Result<PagingPlan, CoreError> {
        if self.schedule.rotation().await?.is_none() {
            return Ok(PagingPlan::default());
        }
        let unpaged = self
            .pages
            .unpaged(now - Duration::hours(LOOKBACK_HOURS), BATCH)
            .await?;
        let open = unpaged
            .incidents
            .into_iter()
            .map(PageReason::Incident)
            .chain(unpaged.signals.into_iter().map(PageReason::Signal))
            .collect();
        Ok(PagingPlan {
            rotation_saved: true,
            settle: self.pages.settled(BATCH).await?,
            open,
            escalate: self.pages.due(now, BATCH).await?,
        })
    }

    async fn settle(&self, id: PageId, now: DateTime<Utc>) -> Result<bool, CoreError> {
        let Some(page) = self.pages.find_for_update(id).await? else {
            return Ok(false);
        };
        if page.is_acknowledged() {
            return Ok(false);
        }
        let reason = self.reason_view(self.subject(page.reason).await?).await?;
        self.acknowledge_page(page, None, reason, now).await?;
        Ok(true)
    }

    async fn open(&self, reason: PageReason, now: DateTime<Utc>) -> Result<bool, CoreError> {
        let Some(rotation) = self.schedule.rotation().await? else {
            return Ok(false);
        };
        let (urgency, opened_at) = match reason {
            PageReason::Incident(id) => match self.waiting_incident(id).await? {
                Some(incident) => (Urgency::of_severity(incident.severity), incident.opened_at),
                None => return Ok(false),
            },
            PageReason::Signal(id) => match self.signals.get(id).await? {
                Some(signal) if signal.closed_at.is_none() && signal.kind.pages() => {
                    (Urgency::of_signal(), signal.opened_at)
                }
                _ => return Ok(false),
            },
        };
        let zone = rotation.handover().timezone();
        let Opening::Page { escalate_at } = opening(urgency, opened_at, now, zone) else {
            return Ok(false);
        };

        let current = self.current(&rotation, now).await?;
        let page = Page::open(
            PageId(generate_uuid_v7()),
            reason,
            PageLevel::Primary.targets(&current),
            escalate_at,
            now,
        );
        if !self.pages.insert(&page).await? {
            return Ok(false);
        }
        let view_reason = self.reason_view(self.subject(reason).await?).await?;
        let view = self.page_view(&page, view_reason).await?;
        self.announce_page(OncallEventKind::OncallPage, &view, now)
            .await?;
        Ok(true)
    }

    async fn escalate(&self, id: PageId, now: DateTime<Utc>) -> Result<bool, CoreError> {
        let Some(mut page) = self.pages.find_for_update(id).await? else {
            return Ok(false);
        };
        if !page.is_due(now) {
            return Ok(false);
        }
        let Some(rotation) = self.schedule.rotation().await? else {
            return Ok(false);
        };
        let subject = self.subject(page.reason).await?;
        let urgency = subject.urgency();
        if urgency.delay().is_none() {
            page.stop_escalating();
            self.pages.save(&page).await?;
            return Ok(false);
        }

        let current = self.current(&rotation, now).await?;
        page.escalate(urgency, &current, now)?;
        self.pages.save(&page).await?;
        let view_reason = self.reason_view(subject).await?;
        let view = self.page_view(&page, view_reason).await?;
        self.announce_page(OncallEventKind::OncallPage, &view, now)
            .await?;
        Ok(true)
    }

    async fn announce_handover(&self, now: DateTime<Utc>) -> Result<bool, CoreError> {
        let Some(rotation) = self.schedule.rotation().await? else {
            return Ok(false);
        };
        let current = self.current(&rotation, now).await?;
        let shift = rotation.shift_at(now)?;
        let last = self.pages.last_handover().await?;
        if last
            .as_ref()
            .is_some_and(|last| last.is_the_shift_of(shift.starts_at, &current.primary))
        {
            return Ok(false);
        }

        let previous = match &last {
            Some(last) => {
                let mut subjects = vec![&last.primary];
                subjects.extend(last.secondary.as_ref());
                let directory = self.directory(subjects).await?;
                Some(OnCallNow {
                    primary: directory.person(&last.primary),
                    secondary: last.secondary.as_ref().map(|s| directory.person(s)),
                    shift_ends_at: last.shift_ends_at,
                })
            }
            None => None,
        };

        let mut open_incidents = Vec::new();
        for incident in self.incidents.recent_open(OPTION_LIMIT).await? {
            open_incidents.push(self.incident_view(incident).await?);
        }
        let mut open_signals = Vec::new();
        for signal in self
            .signals
            .list_open(None, None, OPTION_LIMIT, None)
            .await?
            .signals
        {
            open_signals.push(self.signal_view(signal).await?);
        }

        let started = ShiftStarted {
            now: self.on_call_now(&current).await?,
            previous,
            open_incidents,
            open_signals,
            quiet_sev3: self.quiet_incidents(&rotation, now).await?,
            postmortems_due: self.postmortems_due(now).await?,
        };
        self.events
            .append(
                OncallEventKind::OncallShiftStarted,
                event_data(&started, "handover payload")?,
                now,
            )
            .await?;
        self.pages
            .save_handover(
                &AnnouncedShift {
                    shift_starts_at: shift.starts_at,
                    primary: current.primary,
                    secondary: current.secondary,
                    shift_ends_at: current.shift_ends_at,
                },
                now,
            )
            .await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
