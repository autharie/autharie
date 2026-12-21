use autharie_auth::Identity;
use autharie_domain::oncall::schedule::{
    OnCallNow, OverrideId, OverrideView, PersonRef, Role, Rotation, RotationView, ScheduleView,
    SwapId, SwapView,
    service::{OverrideRequest, ScheduleServiceImpl},
};
use autharie_macros::transactional;
use chrono::{DateTime, Utc};

use crate::{AutharieService, CoreError, policy::PlatformRightsPolicy};

impl AutharieService {
    #[transactional(oncall_schedule, oncall_event, fleet_audit)]
    pub async fn oncall_now(
        &self,
        identity: Identity,
        at: DateTime<Utc>,
    ) -> Result<OnCallNow, CoreError> {
        ScheduleServiceImpl::new(
            oncall_schedule_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .now(identity, at)
        .await
    }

    #[transactional(oncall_schedule, oncall_event, fleet_audit)]
    pub async fn oncall_schedule(
        &self,
        identity: Identity,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<ScheduleView, CoreError> {
        ScheduleServiceImpl::new(
            oncall_schedule_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .schedule(identity, from, to)
        .await
    }

    #[transactional(oncall_schedule, oncall_event, fleet_audit)]
    pub async fn oncall_rotation(&self, identity: Identity) -> Result<RotationView, CoreError> {
        ScheduleServiceImpl::new(
            oncall_schedule_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .rotation(identity)
        .await
    }

    #[transactional(oncall_schedule, oncall_event, fleet_audit)]
    pub async fn save_oncall_rotation(
        &self,
        identity: Identity,
        rotation: Rotation,
        now: DateTime<Utc>,
    ) -> Result<RotationView, CoreError> {
        ScheduleServiceImpl::new(
            oncall_schedule_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .save_rotation(identity, rotation, now)
        .await
    }

    #[transactional(oncall_schedule, oncall_event, fleet_audit)]
    pub async fn create_oncall_override(
        &self,
        identity: Identity,
        request: OverrideRequest,
        now: DateTime<Utc>,
    ) -> Result<OverrideView, CoreError> {
        ScheduleServiceImpl::new(
            oncall_schedule_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .create_override(identity, request, now)
        .await
    }

    #[transactional(oncall_schedule, oncall_event, fleet_audit)]
    pub async fn delete_oncall_override(
        &self,
        identity: Identity,
        id: OverrideId,
        now: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        ScheduleServiceImpl::new(
            oncall_schedule_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .delete_override(identity, id, now)
        .await
    }

    #[transactional(oncall_schedule, oncall_event, fleet_audit)]
    pub async fn request_oncall_swap(
        &self,
        identity: Identity,
        role: Role,
        shift_starts_at: DateTime<Utc>,
        target: PersonRef,
        now: DateTime<Utc>,
    ) -> Result<SwapView, CoreError> {
        ScheduleServiceImpl::new(
            oncall_schedule_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .request_swap(identity, role, shift_starts_at, target, now)
        .await
    }

    #[transactional(oncall_schedule, oncall_event, fleet_audit)]
    pub async fn accept_oncall_swap(
        &self,
        identity: Identity,
        id: SwapId,
        now: DateTime<Utc>,
    ) -> Result<SwapView, CoreError> {
        ScheduleServiceImpl::new(
            oncall_schedule_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .accept_swap(identity, id, now)
        .await
    }

    #[transactional(oncall_schedule, oncall_event, fleet_audit)]
    pub async fn refuse_oncall_swap(
        &self,
        identity: Identity,
        id: SwapId,
        now: DateTime<Utc>,
    ) -> Result<SwapView, CoreError> {
        ScheduleServiceImpl::new(
            oncall_schedule_repository,
            oncall_event_repository,
            fleet_audit_repository,
            PlatformRightsPolicy::new(),
        )
        .refuse_swap(identity, id, now)
        .await
    }
}
