pub mod commands;
pub mod ports;
pub mod service;

use std::{fmt, str::FromStr};

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

use crate::{CoreError, deployments::DeploymentId, organisation::OrganisationId, user::UserId};

pub const MAX_SUBJECT_LENGTH: usize = 200;
pub const MAX_MESSAGE_LENGTH: usize = 10_000;
pub const MAX_CATEGORY_LENGTH: usize = 60;
pub const MAX_APPLICATION_LENGTH: usize = 100;
pub const MAX_DOCUMENT_BYTES: usize = 200_000;
pub const DEFAULT_PAGE_SIZE: usize = 20;
pub const MAX_PAGE_SIZE: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SupportError {
    #[error("{field}: {reason}")]
    Invalid { field: &'static str, reason: String },

    #[error("no ticket '{id}'")]
    NotFound { id: TicketId },

    #[error("ticket '{id}' is done and takes no more messages")]
    TicketClosed { id: TicketId },

    #[error("ticket '{id}' is already done")]
    AlreadyDone { id: TicketId },

    #[error("ticket '{id}' is not done")]
    NotDone { id: TicketId },
}

impl SupportError {
    fn invalid(field: &'static str, reason: impl Into<String>) -> Self {
        Self::Invalid {
            field,
            reason: reason.into(),
        }
    }
}

macro_rules! uuid_id {
    ($name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

uuid_id!(TicketId);
uuid_id!(MessageId);
uuid_id!(OutboxId);

fn trimmed_within(field: &'static str, value: &str, max: usize) -> Result<String, SupportError> {
    let value = value.trim();
    let length = value.chars().count();

    if length == 0 || length > max {
        return Err(SupportError::invalid(
            field,
            format!("must hold between 1 and {max} characters"),
        ));
    }

    Ok(value.to_string())
}

macro_rules! bounded_text {
    ($name:ident, $field:literal, $max:expr) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<&str> for $name {
            type Error = SupportError;

            fn try_from(value: &str) -> Result<Self, Self::Error> {
                trimmed_within($field, value, $max).map(Self)
            }
        }

        impl TryFrom<String> for $name {
            type Error = SupportError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::try_from(value.as_str())
            }
        }
    };
}

bounded_text!(Subject, "subject", MAX_SUBJECT_LENGTH);
bounded_text!(MessageBody, "body", MAX_MESSAGE_LENGTH);
bounded_text!(Category, "category", MAX_CATEGORY_LENGTH);
bounded_text!(Application, "application", MAX_APPLICATION_LENGTH);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct TicketReference(String);

impl TicketReference {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&str> for TicketReference {
    type Error = SupportError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        let digits = value.strip_prefix("AUT-").unwrap_or_default();

        if digits.len() < 6 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(SupportError::invalid(
                "reference",
                "must read AUT- followed by at least six digits",
            ));
        }

        Ok(Self(value.to_string()))
    }
}

impl TryFrom<String> for TicketReference {
    type Error = SupportError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::try_from(value.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct BoundedJson(Value);

impl BoundedJson {
    pub fn as_value(&self) -> &Value {
        &self.0
    }

    pub fn empty_object() -> Self {
        Self(Value::Object(serde_json::Map::new()))
    }

    pub fn empty_array() -> Self {
        Self(Value::Array(Vec::new()))
    }
}

impl TryFrom<Value> for BoundedJson {
    type Error = SupportError;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        let size = serde_json::to_vec(&value)
            .map_err(|e| SupportError::invalid("document", e.to_string()))?
            .len();

        if size > MAX_DOCUMENT_BYTES {
            return Err(SupportError::invalid(
                "document",
                format!("must not exceed {MAX_DOCUMENT_BYTES} bytes"),
            ));
        }

        Ok(Self(value))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Blocked,
    Degraded,
    Question,
}

impl Severity {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Blocked => "blocked",
            Self::Degraded => "degraded",
            Self::Question => "question",
        }
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Severity {
    type Err = SupportError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "blocked" => Ok(Self::Blocked),
            "degraded" => Ok(Self::Degraded),
            "question" => Ok(Self::Question),
            _ => Err(SupportError::invalid(
                "severity",
                "must be blocked, degraded or question",
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketStatus {
    Open,
    Wait,
    Done,
}

impl TicketStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Wait => "wait",
            Self::Done => "done",
        }
    }
}

impl fmt::Display for TicketStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TicketStatus {
    type Err = SupportError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "open" => Ok(Self::Open),
            "wait" => Ok(Self::Wait),
            "done" => Ok(Self::Done),
            _ => Err(SupportError::invalid(
                "status",
                "must be open, wait or done",
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthorKind {
    Customer,
    Support,
    Agent,
    Note,
}

impl AuthorKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Customer => "customer",
            Self::Support => "support",
            Self::Agent => "agent",
            Self::Note => "note",
        }
    }
}

impl fmt::Display for AuthorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AuthorKind {
    type Err = SupportError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "customer" => Ok(Self::Customer),
            "support" => Ok(Self::Support),
            "agent" => Ok(Self::Agent),
            "note" => Ok(Self::Note),
            _ => Err(SupportError::invalid(
                "author_kind",
                "must be customer, support, agent or note",
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    Organisation,
    Deployment(DeploymentId),
}

impl Scope {
    pub fn parse(kind: &str, deployment: Option<DeploymentId>) -> Result<Self, SupportError> {
        match (kind, deployment) {
            ("organisation", None) => Ok(Self::Organisation),
            ("organisation", Some(_)) => Err(SupportError::invalid(
                "deployment_id",
                "must be absent for an organisation ticket",
            )),
            ("deployment", Some(id)) => Ok(Self::Deployment(id)),
            ("deployment", None) => Err(SupportError::invalid(
                "deployment_id",
                "is required for a deployment ticket",
            )),
            _ => Err(SupportError::invalid(
                "scope",
                "must be organisation or deployment",
            )),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Organisation => "organisation",
            Self::Deployment(_) => "deployment",
        }
    }

    pub fn deployment(&self) -> Option<DeploymentId> {
        match self {
            Self::Organisation => None,
            Self::Deployment(id) => Some(*id),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum EventKind {
    #[serde(rename = "ticket.created")]
    TicketCreated,
    #[serde(rename = "message.created")]
    MessageCreated,
    #[serde(rename = "ticket.status_changed")]
    StatusChanged,
}

impl EventKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::TicketCreated => "ticket.created",
            Self::MessageCreated => "message.created",
            Self::StatusChanged => "ticket.status_changed",
        }
    }
}

impl fmt::Display for EventKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for EventKind {
    type Err = SupportError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "ticket.created" => Ok(Self::TicketCreated),
            "message.created" => Ok(Self::MessageCreated),
            "ticket.status_changed" => Ok(Self::StatusChanged),
            _ => Err(SupportError::invalid("event", "is not a support event")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requester {
    pub id: UserId,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticket {
    pub id: TicketId,
    pub reference: TicketReference,
    pub organisation_id: OrganisationId,
    pub requester: Requester,
    pub scope: Scope,
    pub category: Category,
    pub severity: Severity,
    pub subject: Subject,
    pub status: TicketStatus,
    pub application: Option<Application>,
    pub context: BoundedJson,
    pub hints: BoundedJson,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Ticket {
    pub fn reply(&mut self, at: DateTime<Utc>) -> Result<(), SupportError> {
        if self.status == TicketStatus::Done {
            return Err(SupportError::TicketClosed { id: self.id });
        }

        self.status = TicketStatus::Open;
        self.updated_at = at;

        Ok(())
    }

    pub fn resolve(&mut self, at: DateTime<Utc>) -> Result<(), SupportError> {
        if self.status == TicketStatus::Done {
            return Err(SupportError::AlreadyDone { id: self.id });
        }

        self.status = TicketStatus::Done;
        self.updated_at = at;

        Ok(())
    }

    pub fn reopen(&mut self, at: DateTime<Utc>) -> Result<(), SupportError> {
        if self.status != TicketStatus::Done {
            return Err(SupportError::NotDone { id: self.id });
        }

        self.status = TicketStatus::Open;
        self.updated_at = at;

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketMessage {
    pub id: MessageId,
    pub ticket_id: TicketId,
    pub author_kind: AuthorKind,
    pub author_name: String,
    pub body: MessageBody,
    pub triage: Option<Value>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketThread {
    pub ticket: Ticket,
    pub messages: Vec<TicketMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketCursor(pub String);

impl TicketCursor {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketPage {
    pub tickets: Vec<Ticket>,
    pub next_cursor: Option<TicketCursor>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupportEvent {
    pub id: OutboxId,
    pub kind: EventKind,
    pub payload: Value,
}

#[derive(Serialize)]
struct RequesterView<'a> {
    id: UserId,
    name: &'a str,
}

#[derive(Serialize)]
struct TicketView<'a> {
    id: TicketId,
    reference: &'a TicketReference,
    organisation_id: OrganisationId,
    scope: &'static str,
    deployment_id: Option<DeploymentId>,
    category: &'a Category,
    severity: Severity,
    subject: &'a Subject,
    status: TicketStatus,
    application: Option<&'a Application>,
    requester: RequesterView<'a>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    context: &'a BoundedJson,
    hints: &'a BoundedJson,
}

#[derive(Serialize)]
struct MessageView<'a> {
    id: MessageId,
    author_kind: AuthorKind,
    author_name: &'a str,
    body: &'a MessageBody,
    created_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct Envelope<'a> {
    id: OutboxId,
    #[serde(rename = "type")]
    kind: EventKind,
    created_at: DateTime<Utc>,
    ticket: TicketView<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<MessageView<'a>>,
}

impl SupportEvent {
    pub fn record(
        id: OutboxId,
        kind: EventKind,
        ticket: &Ticket,
        message: Option<&TicketMessage>,
        at: DateTime<Utc>,
    ) -> Result<Self, CoreError> {
        let envelope = Envelope {
            id,
            kind,
            created_at: at,
            ticket: TicketView {
                id: ticket.id,
                reference: &ticket.reference,
                organisation_id: ticket.organisation_id,
                scope: ticket.scope.as_str(),
                deployment_id: ticket.scope.deployment(),
                category: &ticket.category,
                severity: ticket.severity,
                subject: &ticket.subject,
                status: ticket.status,
                application: ticket.application.as_ref(),
                requester: RequesterView {
                    id: ticket.requester.id,
                    name: &ticket.requester.name,
                },
                created_at: ticket.created_at,
                updated_at: ticket.updated_at,
                context: &ticket.context,
                hints: &ticket.hints,
            },
            message: message.map(|message| MessageView {
                id: message.id,
                author_kind: message.author_kind,
                author_name: &message.author_name,
                body: &message.body,
                created_at: message.created_at,
            }),
        };

        let payload = serde_json::to_value(&envelope).map_err(|e| {
            CoreError::InternalError(format!("cannot serialise the support event: {e}"))
        })?;

        Ok(Self { id, kind, payload })
    }
}

pub const MAX_ATTEMPTS: i32 = 8;
pub const LEASE_MINUTES: i64 = 2;
pub const CLAIM_BATCH: usize = 20;
const BACKOFF_MINUTES: [i64; 5] = [1, 5, 30, 120, 720];
const ERROR_LIMIT: usize = 500;

pub fn retry_delay(attempts: i32) -> chrono::Duration {
    let index = usize::try_from(attempts.saturating_sub(1)).unwrap_or(0);
    let minutes = BACKOFF_MINUTES
        .get(index)
        .copied()
        .unwrap_or(BACKOFF_MINUTES[BACKOFF_MINUTES.len() - 1]);

    chrono::Duration::minutes(minutes)
}

pub fn gives_up(attempts: i32) -> bool {
    attempts >= MAX_ATTEMPTS
}

pub fn short_error(text: &str) -> String {
    text.chars().take(ERROR_LIMIT).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboxState {
    Pending,
    Sent,
    Failed,
}

impl OutboxState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Sent => "sent",
            Self::Failed => "failed",
        }
    }

    pub fn blocks_successors(&self) -> bool {
        matches!(self, Self::Pending)
    }
}

pub fn may_send(
    candidate: (DateTime<Utc>, Uuid),
    siblings: &[(DateTime<Utc>, Uuid, OutboxState)],
) -> bool {
    !siblings
        .iter()
        .any(|(at, id, state)| (*at, *id) < candidate && state.blocks_successors())
}

#[derive(Debug, Clone, PartialEq)]
pub struct OutboxEntry {
    pub id: OutboxId,
    pub kind: EventKind,
    pub payload: Value,
    pub attempts: i32,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn invalid_field(error: SupportError) -> &'static str {
        let SupportError::Invalid { field, .. } = error else {
            panic!("not a bound violation: {error}");
        };
        field
    }

    fn ticket(status: TicketStatus) -> Ticket {
        let at = Utc::now();
        Ticket {
            id: TicketId(Uuid::from_u128(1)),
            reference: TicketReference::try_from("AUT-000123").unwrap(),
            organisation_id: OrganisationId(Uuid::from_u128(2)),
            requester: Requester {
                id: UserId(Uuid::from_u128(3)),
                name: "Ada".to_string(),
            },
            scope: Scope::Organisation,
            category: Category::try_from("billing").unwrap(),
            severity: Severity::Question,
            subject: Subject::try_from("s").unwrap(),
            status,
            application: None,
            context: BoundedJson::empty_object(),
            hints: BoundedJson::empty_array(),
            created_at: at,
            updated_at: at,
        }
    }

    #[test]
    fn a_subject_is_trimmed_and_bounded() {
        assert_eq!(Subject::try_from("  hi ").unwrap().as_str(), "hi");
        assert!(Subject::try_from("   ").is_err());
        assert!(Subject::try_from("a".repeat(200)).is_ok());
        assert!(Subject::try_from("a".repeat(201)).is_err());
        assert_eq!(invalid_field(Subject::try_from("").unwrap_err()), "subject");
    }

    #[test]
    fn a_message_holds_up_to_ten_thousand_characters() {
        assert!(MessageBody::try_from("é".repeat(10_000)).is_ok());
        assert!(MessageBody::try_from("é".repeat(10_001)).is_err());
        assert!(MessageBody::try_from("").is_err());
    }

    #[test]
    fn a_category_and_an_application_are_bounded() {
        assert!(Category::try_from("a".repeat(60)).is_ok());
        assert!(Category::try_from("a".repeat(61)).is_err());
        assert!(Application::try_from("a".repeat(100)).is_ok());
        assert!(Application::try_from("a".repeat(101)).is_err());
        assert!(Application::try_from(" ").is_err());
    }

    #[test]
    fn a_reference_reads_aut_then_digits() {
        assert!(TicketReference::try_from("AUT-000123").is_ok());
        assert!(TicketReference::try_from("AUT-1234567").is_ok());
        for value in ["", "AUT-", "AUT-123", "AUT-12345a", "aut-000123", "000123"] {
            assert!(TicketReference::try_from(value).is_err(), "{value:?}");
        }
    }

    #[test]
    fn a_deployment_scope_needs_a_deployment() {
        let id = DeploymentId(Uuid::from_u128(9));

        assert_eq!(
            Scope::parse("deployment", Some(id)).unwrap(),
            Scope::Deployment(id)
        );
        assert_eq!(
            Scope::parse("organisation", None).unwrap(),
            Scope::Organisation
        );
        assert_eq!(
            invalid_field(Scope::parse("deployment", None).unwrap_err()),
            "deployment_id"
        );
        assert!(Scope::parse("organisation", Some(id)).is_err());
        assert!(Scope::parse("planet", None).is_err());
    }

    #[test]
    fn a_document_over_two_hundred_thousand_bytes_is_refused() {
        let at_limit = Value::String("a".repeat(MAX_DOCUMENT_BYTES - 2));
        let over = Value::String("a".repeat(MAX_DOCUMENT_BYTES - 1));

        assert!(BoundedJson::try_from(at_limit).is_ok());
        assert!(BoundedJson::try_from(over).is_err());
    }

    #[test]
    fn the_enums_round_trip_through_their_names() {
        for severity in [Severity::Blocked, Severity::Degraded, Severity::Question] {
            assert_eq!(severity.as_str().parse::<Severity>().unwrap(), severity);
        }
        for status in [TicketStatus::Open, TicketStatus::Wait, TicketStatus::Done] {
            assert_eq!(status.as_str().parse::<TicketStatus>().unwrap(), status);
        }
        for kind in [
            AuthorKind::Customer,
            AuthorKind::Support,
            AuthorKind::Agent,
            AuthorKind::Note,
        ] {
            assert_eq!(kind.as_str().parse::<AuthorKind>().unwrap(), kind);
        }
        for kind in [
            EventKind::TicketCreated,
            EventKind::MessageCreated,
            EventKind::StatusChanged,
        ] {
            assert_eq!(kind.as_str().parse::<EventKind>().unwrap(), kind);
        }
        assert!("urgent".parse::<Severity>().is_err());
    }

    #[test]
    fn replying_reopens_a_waiting_ticket_and_is_refused_when_done() {
        let at = Utc::now() + chrono::Duration::seconds(5);

        let mut waiting = ticket(TicketStatus::Wait);
        waiting.reply(at).unwrap();
        assert_eq!(waiting.status, TicketStatus::Open);
        assert_eq!(waiting.updated_at, at);

        let mut done = ticket(TicketStatus::Done);
        assert!(matches!(
            done.reply(at),
            Err(SupportError::TicketClosed { .. })
        ));
    }

    #[test]
    fn a_ticket_is_resolved_once_and_reopened_only_when_done() {
        let at = Utc::now();
        let mut open = ticket(TicketStatus::Open);

        assert!(matches!(open.reopen(at), Err(SupportError::NotDone { .. })));
        open.resolve(at).unwrap();
        assert!(matches!(
            open.resolve(at),
            Err(SupportError::AlreadyDone { .. })
        ));
        open.reopen(at).unwrap();
        assert_eq!(open.status, TicketStatus::Open);
    }

    #[test]
    fn the_payload_carries_the_ticket_and_the_message() {
        let ticket = ticket(TicketStatus::Open);
        let message = TicketMessage {
            id: MessageId(Uuid::from_u128(4)),
            ticket_id: ticket.id,
            author_kind: AuthorKind::Customer,
            author_name: "Ada".to_string(),
            body: MessageBody::try_from("help").unwrap(),
            triage: None,
            created_at: ticket.created_at,
        };
        let id = OutboxId(Uuid::from_u128(5));

        let event = SupportEvent::record(
            id,
            EventKind::MessageCreated,
            &ticket,
            Some(&message),
            ticket.created_at,
        )
        .unwrap();

        assert_eq!(event.payload["id"], json!(id.to_string()));
        assert_eq!(event.payload["type"], json!("message.created"));
        assert_eq!(event.payload["ticket"]["reference"], json!("AUT-000123"));
        assert_eq!(event.payload["ticket"]["scope"], json!("organisation"));
        assert_eq!(event.payload["ticket"]["deployment_id"], Value::Null);
        assert_eq!(event.payload["ticket"]["requester"]["name"], json!("Ada"));
        assert_eq!(event.payload["ticket"]["context"], json!({}));
        assert_eq!(event.payload["ticket"]["hints"], json!([]));
        assert_eq!(event.payload["message"]["author_kind"], json!("customer"));
        assert_eq!(event.payload["message"]["body"], json!("help"));
    }

    #[test]
    fn a_status_change_carries_no_message() {
        let ticket = ticket(TicketStatus::Done);

        let event = SupportEvent::record(
            OutboxId(Uuid::from_u128(5)),
            EventKind::StatusChanged,
            &ticket,
            None,
            ticket.updated_at,
        )
        .unwrap();

        assert!(event.payload.get("message").is_none());
        assert_eq!(event.payload["ticket"]["status"], json!("done"));
    }

    #[test]
    fn the_back_off_follows_the_schedule_and_clamps() {
        let minutes = |attempts| retry_delay(attempts).num_minutes();

        assert_eq!([1, 2, 3, 4, 5].map(minutes), [1, 5, 30, 120, 720]);
        assert_eq!([6, 7, 8, 50].map(minutes), [720, 720, 720, 720]);
        assert_eq!(minutes(0), 1);
    }

    #[test]
    fn the_event_is_given_up_at_eight_attempts() {
        assert!(!gives_up(7));
        assert!(gives_up(8));
        assert!(gives_up(9));
    }

    #[test]
    fn an_error_is_cut_to_five_hundred_characters() {
        assert_eq!(short_error("boom"), "boom");
        assert_eq!(short_error(&"é".repeat(900)).chars().count(), 500);
    }

    #[test]
    fn only_a_pending_earlier_event_blocks_a_later_one() {
        let at = Utc::now();
        let earlier = |state| [(at, Uuid::from_u128(1), state)];
        let later = (at, Uuid::from_u128(2));

        assert!(!may_send(later, &earlier(OutboxState::Pending)));
        assert!(may_send(later, &earlier(OutboxState::Sent)));
        assert!(may_send(later, &earlier(OutboxState::Failed)));
    }

    #[test]
    fn a_later_event_never_blocks_an_earlier_one() {
        let at = Utc::now();
        let later = [(at, Uuid::from_u128(2), OutboxState::Pending)];

        assert!(may_send((at, Uuid::from_u128(1)), &later));
        assert!(may_send(
            (at, Uuid::from_u128(1)),
            &[(
                at + chrono::Duration::seconds(1),
                Uuid::from_u128(0),
                OutboxState::Pending
            )]
        ));
        assert!(!may_send(
            (at + chrono::Duration::seconds(1), Uuid::from_u128(0)),
            &later
        ));
    }
}
