//! The feed a chat client follows to show incidents, signals and the on-call
//! schedule.
//!
//! An event is written in the same transaction as the change it describes,
//! so a change cannot happen without its event. Its `sequence` only grows: a
//! client reads after the last sequence it processed and, after a restart,
//! resumes from the last one it confirmed. A client that receives an event
//! twice recognises it by `id`.
//!
//! `data` is a JSON object whose shape depends on `type`. Each shape is
//! defined next to the feature that writes it.

use std::fmt;

use chrono::{DateTime, Utc};
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::CoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
pub struct OncallEventId(pub Uuid);

/// Every kind of event there is. Renamed one by one, like `SignalKind`, so
/// the database and the wire carry the same name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
pub enum OncallEventKind {
    #[serde(rename = "signal.opened")]
    SignalOpened,
    #[serde(rename = "signal.closed")]
    SignalClosed,
    #[serde(rename = "incident.opened")]
    IncidentOpened,
    #[serde(rename = "incident.taken")]
    IncidentTaken,
    #[serde(rename = "incident.severity_changed")]
    IncidentSeverityChanged,
    #[serde(rename = "incident.note_added")]
    IncidentNoteAdded,
    #[serde(rename = "incident.signal_attached")]
    IncidentSignalAttached,
    #[serde(rename = "incident.all_signals_closed")]
    IncidentAllSignalsClosed,
    #[serde(rename = "incident.resolved")]
    IncidentResolved,
    #[serde(rename = "oncall.page")]
    OncallPage,
    #[serde(rename = "oncall.page_acknowledged")]
    OncallPageAcknowledged,
    #[serde(rename = "oncall.shift_started")]
    OncallShiftStarted,
    #[serde(rename = "oncall.swap_requested")]
    OncallSwapRequested,
}

impl OncallEventKind {
    pub const ALL: [Self; 13] = [
        Self::SignalOpened,
        Self::SignalClosed,
        Self::IncidentOpened,
        Self::IncidentTaken,
        Self::IncidentSeverityChanged,
        Self::IncidentNoteAdded,
        Self::IncidentSignalAttached,
        Self::IncidentAllSignalsClosed,
        Self::IncidentResolved,
        Self::OncallPage,
        Self::OncallPageAcknowledged,
        Self::OncallShiftStarted,
        Self::OncallSwapRequested,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SignalOpened => "signal.opened",
            Self::SignalClosed => "signal.closed",
            Self::IncidentOpened => "incident.opened",
            Self::IncidentTaken => "incident.taken",
            Self::IncidentSeverityChanged => "incident.severity_changed",
            Self::IncidentNoteAdded => "incident.note_added",
            Self::IncidentSignalAttached => "incident.signal_attached",
            Self::IncidentAllSignalsClosed => "incident.all_signals_closed",
            Self::IncidentResolved => "incident.resolved",
            Self::OncallPage => "oncall.page",
            Self::OncallPageAcknowledged => "oncall.page_acknowledged",
            Self::OncallShiftStarted => "oncall.shift_started",
            Self::OncallSwapRequested => "oncall.swap_requested",
        }
    }
}

impl fmt::Display for OncallEventKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for OncallEventKind {
    type Err = CoreError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == value)
            .ok_or_else(|| CoreError::InternalError(format!("unknown on-call event '{value}'")))
    }
}

/// One entry of the feed, as a client reads it.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct OncallEvent {
    pub id: OncallEventId,
    /// Strictly increasing across the feed. Gaps are possible.
    pub sequence: i64,
    #[serde(rename = "type")]
    pub kind: OncallEventKind,
    pub at: DateTime<Utc>,
    /// The object the event is about, with its offered actions.
    #[schema(value_type = Object)]
    pub data: serde_json::Value,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn every_kind_round_trips_through_its_name() {
        for kind in OncallEventKind::ALL {
            assert_eq!(kind.as_str().parse::<OncallEventKind>().unwrap(), kind);
            assert_eq!(
                serde_json::to_value(kind).unwrap(),
                json!(kind.as_str()),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn an_event_serialises_to_the_frozen_envelope() {
        let at = DateTime::parse_from_rfc3339("2026-12-20T14:03:11Z")
            .unwrap()
            .with_timezone(&Utc);
        let event = OncallEvent {
            id: OncallEventId(Uuid::nil()),
            sequence: 1042,
            kind: OncallEventKind::IncidentOpened,
            at,
            data: json!({ "incident": { "number": 7 } }),
        };

        assert_eq!(
            serde_json::to_value(event).unwrap(),
            json!({
                "id": "00000000-0000-0000-0000-000000000000",
                "sequence": 1042,
                "type": "incident.opened",
                "at": "2026-12-20T14:03:11Z",
                "data": { "incident": { "number": 7 } }
            })
        );
    }
}
