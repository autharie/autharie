use std::collections::HashMap;

use autharie_auth::Identity;
use autharie_domain::dataplane::value_objects::DataPlaneId;
use autharie_domain::deployments::{
    Deployment, DeploymentId,
    instance_health::{
        InstanceHealth, InstanceHealthRecorded, InstanceHealthReport, InstanceHealthRepository,
        InstanceHealthServiceImpl,
    },
    reachability_history::{
        AvailabilityHistory, DeploymentDowntime, DeploymentUptime, FirstChecks, ReachabilityCheck,
        ReachabilityCheckRepository, expected_to_answer,
        history_service::AvailabilityHistoryServiceImpl, observed_after,
        service::ReachabilityServiceImpl,
    },
};
use autharie_domain::organisation::OrganisationId;
use autharie_macros::transactional;
use chrono::{DateTime, Duration, Utc};

use crate::{
    AutharieService, CoreError,
    infrastructure::role::permissions_in,
    policy::{AuthariePolicy, PlatformRightsPolicy},
};

impl AutharieService {
    #[transactional(reachability_check)]
    pub async fn record_reachability_check(
        &self,
        check: ReachabilityCheck,
    ) -> Result<(), CoreError> {
        reachability_check_repository.record_check(check).await
    }

    #[transactional(instance_health, data_plane, deployment)]
    pub async fn record_instance_health(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
        reports: &[InstanceHealthReport],
    ) -> Result<InstanceHealthRecorded, CoreError> {
        InstanceHealthServiceImpl::new(
            instance_health_repository,
            data_plane_repository,
            deployment_repository,
        )
        .record(identity, dataplane_id, reports)
        .await
    }

    #[transactional(instance_health)]
    pub async fn list_instance_health(&self) -> Result<Vec<InstanceHealth>, CoreError> {
        instance_health_repository.list_all().await
    }

    #[transactional(reachability_check)]
    pub async fn first_reachability_checks(
        &self,
        deployment_id: DeploymentId,
    ) -> Result<FirstChecks, CoreError> {
        reachability_check_repository
            .first_checks(deployment_id)
            .await
    }

    #[transactional(reachability_check)]
    pub async fn get_deployment_uptime(
        &self,
        identity: Identity,
        deployment_id: DeploymentId,
    ) -> Result<DeploymentUptime, CoreError> {
        let service = ReachabilityServiceImpl::new(
            reachability_check_repository,
            PlatformRightsPolicy::new(),
        );

        service.get_uptime(identity, deployment_id).await
    }

    #[transactional(reachability_check)]
    pub async fn get_deployment_downtime(
        &self,
        identity: Identity,
        deployment_id: DeploymentId,
        since: DateTime<Utc>,
    ) -> Result<DeploymentDowntime, CoreError> {
        let service = ReachabilityServiceImpl::new(
            reachability_check_repository,
            PlatformRightsPolicy::new(),
        );

        service.get_downtime(identity, deployment_id, since).await
    }

    #[transactional(reachability_check, deployment)]
    pub async fn get_deployment_availability(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        days: u32,
    ) -> Result<AvailabilityHistory, CoreError> {
        AvailabilityHistoryServiceImpl::new(
            reachability_check_repository,
            deployment_repository,
            AuthariePolicy::new(permissions_in(&tx)),
        )
        .history(identity, organisation_id, deployment_id, days)
        .await
    }

    /// Since when each of `deployments` has been unreachable. For deployments
    /// the caller has already been allowed to see; no identity is checked here.
    #[transactional(reachability_check)]
    pub async fn unreachable_since(
        &self,
        deployments: &[Deployment],
    ) -> Result<HashMap<DeploymentId, DateTime<Utc>>, CoreError> {
        let expected: Vec<DeploymentId> = deployments
            .iter()
            .filter(|deployment| expected_to_answer(&deployment.status))
            .map(|deployment| deployment.id)
            .collect();
        if expected.is_empty() {
            return Ok(HashMap::new());
        }

        reachability_check_repository
            .unreachable_since(&expected, observed_after(Utc::now()))
            .await
    }

    #[transactional(reachability_check)]
    pub async fn purge_old_reachability_checks(
        &self,
        retention: Duration,
    ) -> Result<u64, CoreError> {
        reachability_check_repository
            .purge_old_checks(retention)
            .await
    }
}
