use std::{fmt, future::Future};

use chrono::{DateTime, Duration, NaiveDate, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use serde::Serialize;
use tracing::{error, warn};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    CoreError,
    incidents::{IncidentId, IncidentView, Severity},
    oncall::{
        actions::{ActionMethod, ActionStyle, OfferedAction},
        feed::SignalView,
        links::OperatorSubject,
        schedule::{Current, OnCallNow, OncallPerson, refused},
    },
    signals::SignalId,
};

pub mod ports;
pub mod service;

pub const LOOKBACK_HOURS: i64 = 24;
pub const BATCH: usize = 50;
const NIGHT_STARTS: u32 = 22;
const DAY_STARTS: u32 = 8;
const CRITICAL_DELAY_MINUTES: i64 = 5;
const STANDARD_DELAY_MINUTES: i64 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
pub struct PageId(pub Uuid);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PageReason {
    Incident(IncidentId),
    Signal(SignalId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PageLevel {
    Primary,
    WithSecondary,
    Escalation,
}

impl PageLevel {
    pub fn get(self) -> u8 {
        match self {
            Self::Primary => 1,
            Self::WithSecondary => 2,
            Self::Escalation => 3,
        }
    }

    pub fn next(self) -> Option<Self> {
        match self {
            Self::Primary => Some(Self::WithSecondary),
            Self::WithSecondary => Some(Self::Escalation),
            Self::Escalation => None,
        }
    }

    pub fn targets(self, current: &Current) -> Vec<OperatorSubject> {
        let mut targets = vec![current.primary.clone()];
        if self != Self::Primary
            && let Some(secondary) = &current.secondary
            && *secondary != current.primary
        {
            targets.push(secondary.clone());
        }
        targets
    }
}

impl TryFrom<i16> for PageLevel {
    type Error = CoreError;

    fn try_from(level: i16) -> Result<Self, Self::Error> {
        match level {
            1 => Ok(Self::Primary),
            2 => Ok(Self::WithSecondary),
            3 => Ok(Self::Escalation),
            other => Err(CoreError::InternalError(format!(
                "'{other}' is not a page level"
            ))),
        }
    }
}

impl fmt::Display for PageLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.get())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Urgency {
    Critical,
    Standard,
    Minor,
}

impl Urgency {
    pub fn of_severity(severity: Severity) -> Self {
        match severity {
            Severity::Sev1 => Self::Critical,
            Severity::Sev2 => Self::Standard,
            Severity::Sev3 => Self::Minor,
        }
    }

    pub fn of_signal() -> Self {
        Self::Standard
    }

    pub fn delay(self) -> Option<Duration> {
        match self {
            Self::Critical => Some(Duration::minutes(CRITICAL_DELAY_MINUTES)),
            Self::Standard => Some(Duration::minutes(STANDARD_DELAY_MINUTES)),
            Self::Minor => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opening {
    Quiet,
    Page { escalate_at: Option<DateTime<Utc>> },
}

pub fn is_night(at: DateTime<Utc>, zone: Tz) -> bool {
    let hour = at.with_timezone(&zone).hour();
    !(DAY_STARTS..NIGHT_STARTS).contains(&hour)
}

pub fn opening(
    urgency: Urgency,
    opened_at: DateTime<Utc>,
    now: DateTime<Utc>,
    zone: Tz,
) -> Opening {
    match urgency.delay() {
        Some(delay) => Opening::Page {
            escalate_at: Some(now + delay),
        },
        None if is_night(opened_at, zone) => Opening::Quiet,
        None => Opening::Page { escalate_at: None },
    }
}

fn local_hour(zone: Tz, date: NaiveDate, hour: u32) -> DateTime<Utc> {
    let local = date.and_hms_opt(hour, 0, 0).unwrap_or_default();
    zone.from_local_datetime(&local)
        .earliest()
        .or_else(|| {
            zone.from_local_datetime(&(local + Duration::hours(1)))
                .earliest()
        })
        .map_or_else(
            || Utc.from_utc_datetime(&local),
            |at| at.with_timezone(&Utc),
        )
}

pub fn night_window(now: DateTime<Utc>, zone: Tz) -> (DateTime<Utc>, DateTime<Utc>) {
    let local = now.with_timezone(&zone);
    let today = local.date_naive();
    let first = if local.hour() >= NIGHT_STARTS {
        today
    } else {
        today - Duration::days(1)
    };
    let from = local_hour(zone, first, NIGHT_STARTS);
    let to = local_hour(zone, first + Duration::days(1), DAY_STARTS).min(now);
    (from, to)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub id: PageId,
    pub reason: PageReason,
    pub level: PageLevel,
    pub targets: Vec<OperatorSubject>,
    pub created_at: DateTime<Utc>,
    pub escalate_at: Option<DateTime<Utc>>,
    pub acknowledged_at: Option<DateTime<Utc>>,
    pub acknowledged_by: Option<OperatorSubject>,
}

impl Page {
    pub fn open(
        id: PageId,
        reason: PageReason,
        targets: Vec<OperatorSubject>,
        escalate_at: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            id,
            reason,
            level: PageLevel::Primary,
            targets,
            created_at: now,
            escalate_at,
            acknowledged_at: None,
            acknowledged_by: None,
        }
    }

    pub fn is_acknowledged(&self) -> bool {
        self.acknowledged_at.is_some()
    }

    pub fn is_due(&self, now: DateTime<Utc>) -> bool {
        !self.is_acknowledged() && self.escalate_at.is_some_and(|at| at <= now)
    }

    pub fn escalate(
        &mut self,
        urgency: Urgency,
        current: &Current,
        now: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        if self.is_acknowledged() {
            return Err(refused("an acknowledged page does not escalate"));
        }
        let level = self
            .level
            .next()
            .ok_or_else(|| refused("a page escalates no further"))?;
        self.level = level;
        self.targets = level.targets(current);
        self.escalate_at = match level {
            PageLevel::Escalation => None,
            _ => urgency.delay().map(|delay| now + delay),
        };
        Ok(())
    }

    pub fn stop_escalating(&mut self) {
        self.escalate_at = None;
    }

    pub fn acknowledge(&mut self, by: Option<OperatorSubject>, now: DateTime<Utc>) -> bool {
        if self.is_acknowledged() {
            return false;
        }
        self.acknowledged_at = Some(now);
        self.acknowledged_by = by;
        self.escalate_at = None;
        true
    }
}

pub fn page_actions(page: &Page) -> Result<Vec<OfferedAction>, CoreError> {
    if page.is_acknowledged() {
        return Ok(Vec::new());
    }
    Ok(vec![OfferedAction::new(
        "oncall.page_ack",
        "J'ai vu",
        ActionStyle::Primary,
        ActionMethod::Post,
        format!("/platform/oncall/pages/{}/ack", page.id.0),
    )?])
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PageReasonView {
    Incident(IncidentView),
    Signal(SignalView),
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct PageView {
    pub id: PageId,
    pub level: u8,
    pub reason: PageReasonView,
    pub targets: Vec<OncallPerson>,
    pub escalate: bool,
    pub actions: Vec<OfferedAction>,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct ShiftStarted {
    pub now: OnCallNow,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous: Option<OnCallNow>,
    pub open_incidents: Vec<IncidentView>,
    pub open_signals: Vec<SignalView>,
    pub quiet_sev3: Vec<IncidentView>,
    pub postmortems_due: Vec<IncidentView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnouncedShift {
    pub shift_starts_at: DateTime<Utc>,
    pub primary: OperatorSubject,
    pub secondary: Option<OperatorSubject>,
    pub shift_ends_at: DateTime<Utc>,
}

impl AnnouncedShift {
    pub fn is_the_shift_of(
        &self,
        shift_starts_at: DateTime<Utc>,
        primary: &OperatorSubject,
    ) -> bool {
        self.shift_starts_at == shift_starts_at && self.primary == *primary
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PagingPlan {
    pub rotation_saved: bool,
    pub settle: Vec<PageId>,
    pub open: Vec<PageReason>,
    pub escalate: Vec<PageId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TickReport {
    pub rotation_saved: bool,
    pub settled: usize,
    pub opened: usize,
    pub escalated: usize,
    pub handover: bool,
    pub failures: usize,
}

pub trait PagingSteps: Send + Sync {
    fn plan(
        &self,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<PagingPlan, CoreError>> + Send;

    fn settle(
        &self,
        id: PageId,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn open(
        &self,
        reason: PageReason,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn escalate(
        &self,
        id: PageId,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn announce_handover(
        &self,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;
}

fn counted(result: Result<bool, CoreError>, what: &str, report: &mut TickReport) -> bool {
    match result {
        Ok(done) => done,
        Err(err) => {
            error!(%err, "paging step failed: {what}");
            report.failures += 1;
            false
        }
    }
}

pub async fn tick<S: PagingSteps>(steps: &S, now: DateTime<Utc>) -> Result<TickReport, CoreError> {
    let plan = steps.plan(now).await?;
    let mut report = TickReport {
        rotation_saved: plan.rotation_saved,
        ..TickReport::default()
    };
    if !plan.rotation_saved {
        warn!("no on-call rotation is saved, nobody is paged");
        return Ok(report);
    }

    for id in plan.settle {
        let done = counted(steps.settle(id, now).await, "settle a page", &mut report);
        report.settled += usize::from(done);
    }
    for reason in plan.open {
        let done = counted(steps.open(reason, now).await, "open a page", &mut report);
        report.opened += usize::from(done);
    }
    for id in plan.escalate {
        let done = counted(
            steps.escalate(id, now).await,
            "escalate a page",
            &mut report,
        );
        report.escalated += usize::from(done);
    }
    report.handover = counted(
        steps.announce_handover(now).await,
        "announce a handover",
        &mut report,
    );
    Ok(report)
}

pub(crate) fn not_found_page() -> CoreError {
    crate::oncall::schedule::not_found("no such page")
}

#[cfg(test)]
mod tests;
