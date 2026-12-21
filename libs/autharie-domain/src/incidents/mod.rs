use std::{fmt, str::FromStr};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize, Serializer};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    CoreError,
    oncall::{actions::OfferedAction, links::OperatorSubject},
    signals::{SignalId, SignalSubject},
};

pub mod actions;
pub mod ports;
pub mod postmortem;
pub mod service;

const TITLE_MAX: usize = 100;
const TEXT_MAX: usize = 2000;
const AUTHOR_MAX: usize = 100;
const REF_MAX: usize = 32;

fn invalid(reason: impl Into<String>) -> CoreError {
    CoreError::InvalidIncident {
        reason: reason.into(),
    }
}

fn refused(reason: impl Into<String>) -> CoreError {
    CoreError::IncidentRefused {
        reason: reason.into(),
    }
}

fn bounded(raw: &str, max: usize, what: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    let length = trimmed.chars().count();
    if length == 0 || length > max {
        return Err(invalid(format!(
            "{what} must have between 1 and {max} characters"
        )));
    }
    Ok(trimmed.to_string())
}

fn serialize_subject<S: Serializer>(
    subject: &Option<OperatorSubject>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match subject {
        Some(subject) => serializer.serialize_str(subject.as_str()),
        None => serializer.serialize_none(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
pub struct IncidentId(pub Uuid);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, ToSchema)]
pub struct IncidentNumber(pub i64);

impl fmt::Display for IncidentNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Sev1,
    Sev2,
    Sev3,
}

impl Severity {
    pub const ALL: [Self; 3] = [Self::Sev1, Self::Sev2, Self::Sev3];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Sev1 => "sev1",
            Self::Sev2 => "sev2",
            Self::Sev3 => "sev3",
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::Sev1 => "SEV1",
            Self::Sev2 => "SEV2",
            Self::Sev3 => "SEV3",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Sev1 => "SEV1 · clients touchés",
            Self::Sev2 => "SEV2 · service dégradé",
            Self::Sev3 => "SEV3 · mineur",
        }
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Severity {
    type Err = CoreError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|severity| severity.as_str() == value)
            .ok_or_else(|| invalid(format!("'{value}' is not a severity")))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct IncidentTitle(String);

impl IncidentTitle {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&str> for IncidentTitle {
    type Error = CoreError;

    fn try_from(raw: &str) -> Result<Self, Self::Error> {
        bounded(raw, TITLE_MAX, "a title").map(Self)
    }
}

impl fmt::Display for IncidentTitle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct IncidentText(String);

impl IncidentText {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&str> for IncidentText {
    type Error = CoreError;

    fn try_from(raw: &str) -> Result<Self, Self::Error> {
        bounded(raw, TEXT_MAX, "a text").map(Self)
    }
}

impl fmt::Display for IncidentText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum IncidentState {
    Open,
    Acknowledged,
    Resolved,
}

impl IncidentState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Acknowledged => "acknowledged",
            Self::Resolved => "resolved",
        }
    }
}

impl FromStr for IncidentState {
    type Err = CoreError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "open" => Ok(Self::Open),
            "acknowledged" => Ok(Self::Acknowledged),
            "resolved" => Ok(Self::Resolved),
            other => Err(CoreError::InternalError(format!(
                "unknown incident state '{other}'"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewIncident {
    pub id: IncidentId,
    pub title: IncidentTitle,
    pub description: Option<IncidentText>,
    pub severity: Severity,
    pub subject: Option<SignalSubject>,
    pub signals: Vec<SignalId>,
    pub opened_at: DateTime<Utc>,
    pub follows: Option<IncidentId>,
}

impl NewIncident {
    pub fn new(
        id: IncidentId,
        title: IncidentTitle,
        severity: Severity,
        opened_at: DateTime<Utc>,
    ) -> Self {
        Self {
            id,
            title,
            description: None,
            severity,
            subject: None,
            signals: Vec::new(),
            opened_at,
            follows: None,
        }
    }

    pub fn described(self, description: Option<IncidentText>) -> Self {
        Self {
            description,
            ..self
        }
    }

    pub fn about(self, subject: Option<SignalSubject>) -> Self {
        Self { subject, ..self }
    }

    pub fn attaching(mut self, signals: impl IntoIterator<Item = SignalId>) -> Self {
        for signal in signals {
            if !self.signals.contains(&signal) {
                self.signals.push(signal);
            }
        }
        self
    }

    pub fn following(self, previous: &Incident) -> Result<Self, CoreError> {
        if previous.state != IncidentState::Resolved {
            return Err(refused("an incident can only follow a resolved incident"));
        }
        Ok(Self {
            follows: Some(previous.id),
            ..self
        })
    }

    pub fn into_incident(self, number: IncidentNumber) -> Incident {
        Incident {
            id: self.id,
            number,
            title: self.title,
            description: self.description,
            severity: self.severity,
            state: IncidentState::Open,
            responsible: None,
            subject: self.subject,
            signals: self.signals,
            opened_at: self.opened_at,
            acknowledged_at: None,
            resolved_at: None,
            resolution: None,
            follows: self.follows,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Incident {
    pub id: IncidentId,
    pub number: IncidentNumber,
    pub title: IncidentTitle,
    pub description: Option<IncidentText>,
    pub severity: Severity,
    pub state: IncidentState,
    #[serde(serialize_with = "serialize_subject")]
    #[schema(value_type = Option<String>)]
    pub responsible: Option<OperatorSubject>,
    pub subject: Option<SignalSubject>,
    pub signals: Vec<SignalId>,
    pub opened_at: DateTime<Utc>,
    pub acknowledged_at: Option<DateTime<Utc>>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub resolution: Option<IncidentText>,
    pub follows: Option<IncidentId>,
}

impl Incident {
    pub fn is_resolved(&self) -> bool {
        self.state == IncidentState::Resolved
    }

    fn ensure_unresolved(&self, what: &str) -> Result<(), CoreError> {
        if self.is_resolved() {
            return Err(refused(format!("a resolved incident cannot {what}")));
        }
        Ok(())
    }

    pub fn take(&mut self, by: OperatorSubject, now: DateTime<Utc>) -> Result<(), CoreError> {
        self.ensure_unresolved("be taken")?;
        self.state = IncidentState::Acknowledged;
        self.responsible = Some(by);
        self.acknowledged_at.get_or_insert(now);
        Ok(())
    }

    pub fn change_severity(&mut self, to: Severity) -> Result<Severity, CoreError> {
        self.ensure_unresolved("change severity")?;
        if self.severity == to {
            return Err(refused(format!("the incident is already {}", to.code())));
        }
        Ok(std::mem::replace(&mut self.severity, to))
    }

    pub fn add_note(&self, _text: &IncidentText) -> Result<(), CoreError> {
        self.ensure_unresolved("receive a note")
    }

    pub fn attach_signal(&mut self, signal: SignalId) -> Result<bool, CoreError> {
        self.ensure_unresolved("receive a signal")?;
        if self.signals.contains(&signal) {
            return Ok(false);
        }
        self.signals.push(signal);
        Ok(true)
    }

    pub fn resolve(&mut self, summary: IncidentText, now: DateTime<Utc>) -> Result<(), CoreError> {
        self.ensure_unresolved("be resolved again")?;
        self.state = IncidentState::Resolved;
        self.resolved_at = Some(now);
        self.resolution = Some(summary);
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
pub struct TimelineEntryId(pub Uuid);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TimelineKind {
    Opened,
    Taken,
    SeverityChanged,
    Note,
    SignalAttached,
    AllSignalsClosed,
    Resolved,
}

impl TimelineKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Opened => "opened",
            Self::Taken => "taken",
            Self::SeverityChanged => "severity_changed",
            Self::Note => "note",
            Self::SignalAttached => "signal_attached",
            Self::AllSignalsClosed => "all_signals_closed",
            Self::Resolved => "resolved",
        }
    }
}

impl FromStr for TimelineKind {
    type Err = CoreError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        [
            Self::Opened,
            Self::Taken,
            Self::SeverityChanged,
            Self::Note,
            Self::SignalAttached,
            Self::AllSignalsClosed,
            Self::Resolved,
        ]
        .into_iter()
        .find(|kind| kind.as_str() == value)
        .ok_or_else(|| CoreError::InternalError(format!("unknown timeline kind '{value}'")))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct NoteSource {
    pub author: String,
    pub written_at: DateTime<Utc>,
}

impl NoteSource {
    pub fn new(author: &str, written_at: DateTime<Utc>) -> Result<Self, CoreError> {
        Ok(Self {
            author: bounded(author, AUTHOR_MAX, "an author")?,
            written_at,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TimelineEntry {
    pub id: TimelineEntryId,
    pub incident_id: IncidentId,
    pub at: DateTime<Utc>,
    #[serde(serialize_with = "serialize_subject")]
    #[schema(value_type = Option<String>)]
    pub actor: Option<OperatorSubject>,
    pub kind: TimelineKind,
    pub text: String,
    pub source: Option<NoteSource>,
}

impl TimelineEntry {
    pub fn record(
        incident_id: IncidentId,
        at: DateTime<Utc>,
        actor: Option<OperatorSubject>,
        kind: TimelineKind,
        text: String,
    ) -> Self {
        Self {
            id: TimelineEntryId(crate::generate_uuid_v7()),
            incident_id,
            at,
            actor,
            kind,
            text,
            source: None,
        }
    }

    pub fn copied_from(self, source: Option<NoteSource>) -> Self {
        Self { source, ..self }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct IncidentView {
    pub incident: Incident,
    pub links: IncidentLinks,
    pub actions: Vec<OfferedAction>,
}

impl IncidentView {
    pub fn of(incident: Incident, links: IncidentLinks) -> Result<Self, CoreError> {
        let actions = actions::incident_actions(&incident)?;
        Ok(Self {
            incident,
            links,
            actions,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct IncidentLinks {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discord: Option<DiscordRefs>,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct IncidentDetail {
    #[serde(flatten)]
    pub view: IncidentView,
    pub timeline: Vec<TimelineEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DiscordRefs {
    pub channel_id: String,
    pub message_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
}

impl DiscordRefs {
    pub fn new(
        channel_id: &str,
        message_id: &str,
        thread_id: Option<&str>,
    ) -> Result<Self, CoreError> {
        let reference = |raw: &str, what: &str| {
            if raw.is_empty() || raw.chars().count() > REF_MAX {
                return Err(invalid(format!(
                    "{what} must have between 1 and {REF_MAX} characters"
                )));
            }
            Ok(raw.to_string())
        };
        Ok(Self {
            channel_id: reference(channel_id, "a channel id")?,
            message_id: reference(message_id, "a message id")?,
            thread_id: thread_id
                .map(|raw| reference(raw, "a thread id"))
                .transpose()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-20T14:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn who(name: &str) -> OperatorSubject {
        OperatorSubject::try_from(name).unwrap()
    }

    fn text(raw: &str) -> IncidentText {
        IncidentText::try_from(raw).unwrap()
    }

    fn new_incident() -> NewIncident {
        NewIncident::new(
            IncidentId(Uuid::new_v4()),
            IncidentTitle::try_from("Heartbeat lost").unwrap(),
            Severity::Sev2,
            at(),
        )
    }

    fn open() -> Incident {
        new_incident().into_incident(IncidentNumber(7))
    }

    fn resolved() -> Incident {
        let mut incident = open();
        incident.resolve(text("fixed"), at()).unwrap();
        incident
    }

    #[test]
    fn a_title_is_trimmed_and_one_to_a_hundred_characters() {
        assert_eq!(
            IncidentTitle::try_from("  db down ").unwrap().as_str(),
            "db down"
        );
        assert!(IncidentTitle::try_from("   ").is_err());
        assert!(IncidentTitle::try_from(&"a".repeat(100)[..]).is_ok());
        assert!(IncidentTitle::try_from(&"a".repeat(101)[..]).is_err());
    }

    #[test]
    fn a_text_is_one_to_two_thousand_characters() {
        assert!(IncidentText::try_from("").is_err());
        assert!(IncidentText::try_from(&"é".repeat(2000)[..]).is_ok());
        assert!(IncidentText::try_from(&"é".repeat(2001)[..]).is_err());
    }

    #[test]
    fn severities_round_trip_and_serialise_lowercase() {
        for severity in Severity::ALL {
            assert_eq!(severity.as_str().parse::<Severity>().unwrap(), severity);
            assert_eq!(
                serde_json::to_value(severity).unwrap(),
                serde_json::json!(severity.as_str())
            );
        }
        assert!("sev4".parse::<Severity>().is_err());
        assert_eq!(Severity::Sev1.label(), "SEV1 · clients touchés");
        assert_eq!(Severity::Sev2.label(), "SEV2 · service dégradé");
        assert_eq!(Severity::Sev3.label(), "SEV3 · mineur");
    }

    #[test]
    fn a_number_is_shown_with_a_hash() {
        assert_eq!(IncidentNumber(7).to_string(), "#7");
    }

    #[test]
    fn a_new_incident_starts_open_with_nobody_responsible() {
        let incident = open();

        assert_eq!(incident.state, IncidentState::Open);
        assert!(incident.responsible.is_none());
        assert!(incident.acknowledged_at.is_none());
        assert!(incident.resolved_at.is_none());
        assert!(incident.resolution.is_none());
    }

    #[test]
    fn taking_an_open_incident_acknowledges_it() {
        let mut incident = open();

        incident.take(who("alice"), at()).unwrap();

        assert_eq!(incident.state, IncidentState::Acknowledged);
        assert_eq!(incident.responsible, Some(who("alice")));
        assert_eq!(incident.acknowledged_at, Some(at()));
    }

    #[test]
    fn taking_an_acknowledged_incident_reassigns_it_and_keeps_the_first_acknowledgement() {
        let mut incident = open();
        incident.take(who("alice"), at()).unwrap();
        let later = at() + chrono::Duration::minutes(5);

        incident.take(who("bob"), later).unwrap();

        assert_eq!(incident.responsible, Some(who("bob")));
        assert_eq!(incident.acknowledged_at, Some(at()));
        assert_eq!(incident.state, IncidentState::Acknowledged);
    }

    #[test]
    fn a_resolved_incident_refuses_every_change_and_stays_as_it_was() {
        let mut incident = resolved();
        let before = incident.clone();

        assert!(incident.take(who("alice"), at()).is_err());
        assert!(incident.change_severity(Severity::Sev1).is_err());
        assert!(incident.add_note(&text("late")).is_err());
        assert!(incident.attach_signal(SignalId(Uuid::new_v4())).is_err());
        assert!(incident.resolve(text("again"), at()).is_err());

        assert_eq!(incident, before);
        assert_eq!(incident.state, IncidentState::Resolved);
    }

    #[test]
    fn a_refusal_is_a_conflict_not_a_validation_error() {
        assert!(matches!(
            resolved().take(who("alice"), at()),
            Err(CoreError::IncidentRefused { .. })
        ));
    }

    #[test]
    fn changing_severity_returns_the_previous_one() {
        let mut incident = open();

        let before = incident.change_severity(Severity::Sev1).unwrap();

        assert_eq!(before, Severity::Sev2);
        assert_eq!(incident.severity, Severity::Sev1);
    }

    #[test]
    fn changing_to_the_same_severity_is_refused() {
        let mut incident = open();

        assert!(incident.change_severity(Severity::Sev2).is_err());
        assert_eq!(incident.severity, Severity::Sev2);
    }

    #[test]
    fn attaching_a_signal_twice_is_a_no_op() {
        let mut incident = open();
        let signal = SignalId(Uuid::new_v4());

        assert!(incident.attach_signal(signal).unwrap());
        assert!(!incident.attach_signal(signal).unwrap());

        assert_eq!(incident.signals, [signal]);
    }

    #[test]
    fn resolving_records_the_time_and_the_summary() {
        let mut incident = open();
        incident.take(who("alice"), at()).unwrap();

        incident.resolve(text("restarted"), at()).unwrap();

        assert_eq!(incident.state, IncidentState::Resolved);
        assert_eq!(incident.resolved_at, Some(at()));
        assert_eq!(incident.resolution, Some(text("restarted")));
        assert_eq!(incident.responsible, Some(who("alice")));
    }

    #[test]
    fn an_open_incident_can_be_resolved_without_being_taken() {
        let mut incident = open();

        incident.resolve(text("self healed"), at()).unwrap();

        assert!(incident.acknowledged_at.is_none());
    }

    #[test]
    fn a_relapse_follows_a_resolved_incident_only() {
        let previous = resolved();

        let relapse = new_incident().following(&previous).unwrap();
        assert_eq!(relapse.follows, Some(previous.id));

        assert!(matches!(
            new_incident().following(&open()),
            Err(CoreError::IncidentRefused { .. })
        ));
    }

    #[test]
    fn a_new_incident_attaches_each_signal_once() {
        let signal = SignalId(Uuid::new_v4());

        let incident = new_incident().attaching([signal, signal]);

        assert_eq!(incident.signals, [signal]);
    }

    #[test]
    fn an_incident_serialises_its_responsible_as_a_plain_string() {
        let mut incident = open();
        incident.take(who("alice"), at()).unwrap();

        let value = serde_json::to_value(&incident).unwrap();

        assert_eq!(value["responsible"], "alice");
        assert_eq!(value["state"], "acknowledged");
        assert_eq!(value["severity"], "sev2");
        assert_eq!(value["number"], 7);
        assert!(value["resolution"].is_null());
    }

    #[test]
    fn a_timeline_entry_without_an_actor_is_the_control_plane() {
        let entry = TimelineEntry::record(
            IncidentId(Uuid::new_v4()),
            at(),
            None,
            TimelineKind::AllSignalsClosed,
            "closed".to_string(),
        );

        let value = serde_json::to_value(&entry).unwrap();

        assert!(value["actor"].is_null());
        assert_eq!(value["kind"], "all_signals_closed");
    }

    #[test]
    fn every_timeline_kind_round_trips_through_its_name() {
        for kind in [
            TimelineKind::Opened,
            TimelineKind::Taken,
            TimelineKind::SeverityChanged,
            TimelineKind::Note,
            TimelineKind::SignalAttached,
            TimelineKind::AllSignalsClosed,
            TimelineKind::Resolved,
        ] {
            assert_eq!(kind.as_str().parse::<TimelineKind>().unwrap(), kind);
            assert_eq!(
                serde_json::to_value(kind).unwrap(),
                serde_json::json!(kind.as_str())
            );
        }
    }

    #[test]
    fn a_note_source_names_an_author_of_at_most_a_hundred_characters() {
        assert!(NoteSource::new("", at()).is_err());
        assert!(NoteSource::new(&"a".repeat(101), at()).is_err());
        assert_eq!(NoteSource::new(" bob ", at()).unwrap().author, "bob");
    }

    #[test]
    fn discord_references_are_opaque_and_at_most_thirty_two_characters() {
        assert!(DiscordRefs::new("1", "2", None).is_ok());
        assert!(DiscordRefs::new("1", "2", Some("3")).is_ok());
        assert!(DiscordRefs::new("", "2", None).is_err());
        assert!(DiscordRefs::new("1", &"9".repeat(33), None).is_err());
        assert!(DiscordRefs::new("1", "2", Some(&"9".repeat(33))).is_err());
    }
}
