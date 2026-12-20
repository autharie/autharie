use std::{future::Future, str::FromStr};

use chrono::{DateTime, Utc};

use crate::{CoreError, signals::SignalId};

use super::{
    DiscordRefs, Incident, IncidentId, IncidentLinks, IncidentNumber, NewIncident, TimelineEntry,
    invalid, postmortem::PostmortemUrl,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IncidentFilter {
    #[default]
    Open,
    Resolved,
    All,
}

impl FromStr for IncidentFilter {
    type Err = CoreError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "open" => Ok(Self::Open),
            "resolved" => Ok(Self::Resolved),
            "all" => Ok(Self::All),
            other => Err(invalid(format!(
                "'{other}' is not an incident filter, use open, resolved or all"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct IncidentPage {
    pub incidents: Vec<Incident>,
    pub next_cursor: Option<String>,
}

#[cfg_attr(test, mockall::automock)]
pub trait IncidentRepository: Send + Sync {
    fn insert(
        &self,
        incident: &NewIncident,
    ) -> impl Future<Output = Result<IncidentNumber, CoreError>> + Send;

    fn find(
        &self,
        id: IncidentId,
    ) -> impl Future<Output = Result<Option<Incident>, CoreError>> + Send;

    fn find_for_update(
        &self,
        id: IncidentId,
    ) -> impl Future<Output = Result<Option<Incident>, CoreError>> + Send;

    fn save(&self, incident: &Incident) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn attach_signal(
        &self,
        incident: IncidentId,
        signal: SignalId,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn recent_open(
        &self,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<Incident>, CoreError>> + Send;

    fn list(
        &self,
        filter: IncidentFilter,
        limit: usize,
        cursor: Option<String>,
    ) -> impl Future<Output = Result<IncidentPage, CoreError>> + Send;

    fn append_timeline(
        &self,
        entry: &TimelineEntry,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn timeline(
        &self,
        incident: IncidentId,
    ) -> impl Future<Output = Result<Vec<TimelineEntry>, CoreError>> + Send;

    fn with_all_signals_closed(
        &self,
        closed: SignalId,
    ) -> impl Future<Output = Result<Vec<Incident>, CoreError>> + Send;

    fn links(
        &self,
        incident: IncidentId,
    ) -> impl Future<Output = Result<IncidentLinks, CoreError>> + Send;

    fn set_discord_link(
        &self,
        incident: IncidentId,
        refs: &DiscordRefs,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn mark_postmortem_published(
        &self,
        incident: IncidentId,
        url: Option<PostmortemUrl>,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn postmortems_due(
        &self,
        resolved_since: DateTime<Utc>,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<Incident>, CoreError>> + Send;
}
