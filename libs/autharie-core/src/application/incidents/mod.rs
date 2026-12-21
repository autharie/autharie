use autharie_auth::Identity;
use autharie_domain::{
    incidents::{
        DiscordRefs, IncidentDetail, IncidentId, IncidentText, IncidentTitle, IncidentView,
        NoteSource, Severity,
        ports::IncidentFilter,
        service::{IncidentServiceImpl, IncidentViewPage, OpenIncident},
    },
    oncall::feed::SignalView,
    signals::SignalId,
};
use autharie_macros::transactional;
use chrono::{DateTime, Utc};

use crate::{AutharieService, CoreError, policy::PlatformRightsPolicy};

impl AutharieService {
    #[transactional(incident, signal, oncall_event, fleet_audit)]
    pub async fn open_incident(
        &self,
        identity: Identity,
        command: OpenIncident,
        now: DateTime<Utc>,
    ) -> Result<IncidentView, CoreError> {
        IncidentServiceImpl::new(
            incident_repository,
            signal_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .open_incident(identity, command, now)
        .await
    }

    #[transactional(incident, signal, oncall_event, fleet_audit)]
    pub async fn open_incident_from_signal(
        &self,
        identity: Identity,
        signal: SignalId,
        title: IncidentTitle,
        severity: Severity,
        now: DateTime<Utc>,
    ) -> Result<IncidentView, CoreError> {
        IncidentServiceImpl::new(
            incident_repository,
            signal_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .open_from_signal(identity, signal, title, severity, now)
        .await
    }

    #[transactional(incident, signal, oncall_event, fleet_audit)]
    pub async fn take_incident(
        &self,
        identity: Identity,
        id: IncidentId,
        now: DateTime<Utc>,
    ) -> Result<IncidentView, CoreError> {
        IncidentServiceImpl::new(
            incident_repository,
            signal_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .take(identity, id, now)
        .await
    }

    #[transactional(incident, signal, oncall_event, fleet_audit)]
    pub async fn change_incident_severity(
        &self,
        identity: Identity,
        id: IncidentId,
        severity: Severity,
        now: DateTime<Utc>,
    ) -> Result<IncidentView, CoreError> {
        IncidentServiceImpl::new(
            incident_repository,
            signal_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .change_severity(identity, id, severity, now)
        .await
    }

    #[transactional(incident, signal, oncall_event, fleet_audit)]
    pub async fn add_incident_note(
        &self,
        identity: Identity,
        id: IncidentId,
        text: IncidentText,
        source: Option<NoteSource>,
        now: DateTime<Utc>,
    ) -> Result<IncidentView, CoreError> {
        IncidentServiceImpl::new(
            incident_repository,
            signal_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .add_note(identity, id, text, source, now)
        .await
    }

    #[transactional(incident, signal, oncall_event, fleet_audit)]
    pub async fn attach_signal_to_incident(
        &self,
        identity: Identity,
        id: IncidentId,
        signal: SignalId,
        now: DateTime<Utc>,
    ) -> Result<IncidentView, CoreError> {
        IncidentServiceImpl::new(
            incident_repository,
            signal_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .attach_signal(identity, id, signal, now)
        .await
    }

    #[transactional(incident, signal, oncall_event, fleet_audit)]
    pub async fn resolve_incident(
        &self,
        identity: Identity,
        id: IncidentId,
        summary: IncidentText,
        now: DateTime<Utc>,
    ) -> Result<IncidentView, CoreError> {
        IncidentServiceImpl::new(
            incident_repository,
            signal_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .resolve(identity, id, summary, now)
        .await
    }

    #[transactional(incident, signal, oncall_event, fleet_audit)]
    pub async fn get_incident(
        &self,
        identity: Identity,
        id: IncidentId,
    ) -> Result<IncidentDetail, CoreError> {
        IncidentServiceImpl::new(
            incident_repository,
            signal_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .get_incident(identity, id)
        .await
    }

    #[transactional(incident, signal, oncall_event, fleet_audit)]
    pub async fn list_incidents(
        &self,
        identity: Identity,
        filter: IncidentFilter,
        limit: usize,
        cursor: Option<String>,
    ) -> Result<IncidentViewPage, CoreError> {
        IncidentServiceImpl::new(
            incident_repository,
            signal_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .list_incidents(identity, filter, limit, cursor)
        .await
    }

    #[transactional(incident, signal, oncall_event, fleet_audit)]
    pub async fn get_signal(
        &self,
        identity: Identity,
        id: SignalId,
    ) -> Result<SignalView, CoreError> {
        IncidentServiceImpl::new(
            incident_repository,
            signal_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .get_signal(identity, id)
        .await
    }

    #[transactional(incident, signal, oncall_event, fleet_audit)]
    pub async fn link_incident_to_discord(
        &self,
        identity: Identity,
        id: IncidentId,
        refs: DiscordRefs,
        now: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        IncidentServiceImpl::new(
            incident_repository,
            signal_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .set_discord_link(identity, id, refs, now)
        .await
    }
}
