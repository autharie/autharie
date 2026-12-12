use autharie_auth::Identity;
use autharie_domain::organisation::OrganisationId;
use autharie_domain::{
    CoreError,
    action::{
        ActionPayload, ActionSource, ActionTarget, ActionType, ActionVersion, TargetKind,
        commands::RecordActionCommand, ports::ActionService, service::ActionServiceImpl,
    },
    dataplane::value_objects::Region,
    dataplane::{
        access::{DataPlaneAccess, DataPlaneAccessService, DataPlaneAccessServiceImpl},
        entities::DataPlane,
        herald_identity::RegisteredDataPlane,
        ports::DataPlaneService,
        reshape::{ReshapeService, ReshapeServiceImpl},
        service::DataPlaneServiceImpl,
        shape::ClusterShape,
        shape::ShapeOptions,
        shape_options::{ShapeOptionsService, ShapeOptionsServiceImpl},
        value_objects::{
            BuildDataplaneCommand, CreateDataplaneCommand, DataPlaneId,
            ListDataPlaneDeploymentsCommand, ServiceIntent,
        },
    },
    deployments::Deployment,
    deployments::commands::{DeploymentOutcome, ReportDeploymentOutcomeCommand},
    upgrades::{
        ports::{UpgradeProgress, UpgradeService},
        service::{UpgradeServiceImpl, upgrade_step_payload},
    },
};
use autharie_macros::transactional;
use autharie_postgres::{
    audit::PostgresFleetAuditRepository, catalog::PostgresReleaseRepository,
    dataplane::PostgresDataPlaneRepository, deployments::PostgresDeploymentRepository,
    organisation::PostgresOrganisationRepository,
};

use crate::{
    AutharieService,
    infrastructure::role::permissions_in,
    policy::{AuthariePolicy, PlatformRightsPolicy},
};

impl ShapeOptionsService for AutharieService {
    #[transactional(data_plane)]
    async fn shape_options(
        &self,
        identity: Identity,
        region: Region,
    ) -> Result<ShapeOptions, CoreError> {
        ShapeOptionsServiceImpl::new(
            data_plane_repository,
            PlatformRightsPolicy::new(),
            self.platform_catalog(),
            self.platform_builds(),
        )
        .shape_options(identity, region)
        .await
    }
}

impl ReshapeService for AutharieService {
    #[transactional(data_plane, fleet_audit)]
    async fn reshape_dataplane(
        &self,
        identity: Identity,
        id: DataPlaneId,
        shape: ClusterShape,
    ) -> Result<DataPlane, CoreError> {
        ReshapeServiceImpl::new(
            data_plane_repository,
            PlatformRightsPolicy::new(),
            self.platform_catalog(),
            fleet_audit_repository,
            self.platform_builds(),
        )
        .reshape_dataplane(identity, id, shape)
        .await
    }
}

impl DataPlaneAccessService for AutharieService {
    #[transactional(data_plane, data_plane_access, organisation, fleet_audit)]
    async fn get_access(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
    ) -> Result<DataPlaneAccess, CoreError> {
        DataPlaneAccessServiceImpl::new(
            data_plane_repository,
            data_plane_access_repository,
            organisation_repository,
            PlatformRightsPolicy::new(),
            fleet_audit_repository,
        )
        .get_access(identity, dataplane_id)
        .await
    }

    #[transactional(data_plane, data_plane_access, organisation, fleet_audit)]
    async fn set_allowed_organisations(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
        organisation_ids: Vec<OrganisationId>,
    ) -> Result<DataPlaneAccess, CoreError> {
        DataPlaneAccessServiceImpl::new(
            data_plane_repository,
            data_plane_access_repository,
            organisation_repository,
            PlatformRightsPolicy::new(),
            fleet_audit_repository,
        )
        .set_allowed_organisations(identity, dataplane_id, organisation_ids)
        .await
    }
}

impl DataPlaneService for AutharieService {
    #[transactional(data_plane, deployment, fleet_audit)]
    async fn create_dataplane(
        &self,
        identity: Identity,
        command: CreateDataplaneCommand,
    ) -> Result<RegisteredDataPlane, CoreError> {
        DataPlaneServiceImpl::new(
            data_plane_repository,
            deployment_repository,
            self.heartbeat_window(),
            PlatformRightsPolicy::new(),
            self.herald_identities(),
            fleet_audit_repository,
        )
        .create_dataplane(identity, command)
        .await
    }

    #[transactional(data_plane, data_plane_access, deployment, organisation, fleet_audit)]
    async fn build_dataplane(
        &self,
        identity: Identity,
        mut command: BuildDataplaneCommand,
    ) -> Result<DataPlane, CoreError> {
        let access = DataPlaneAccessServiceImpl::new(
            PostgresDataPlaneRepository::new(&tx),
            data_plane_access_repository,
            organisation_repository,
            PlatformRightsPolicy::new(),
            PostgresFleetAuditRepository::new(&tx),
        );
        let allowed = match command.organisation_ids.take() {
            Some(ids) => Some(
                access
                    .prepare_build(identity.clone(), command.blueprint, ids)
                    .await?,
            ),
            None => None,
        };

        let plane = DataPlaneServiceImpl::new(
            data_plane_repository,
            deployment_repository,
            self.heartbeat_window(),
            PlatformRightsPolicy::new(),
            self.herald_identities(),
            fleet_audit_repository,
        )
        .with_platform_builds(self.platform_builds())
        .build_dataplane(identity, command)
        .await?;

        if let Some(allowed) = allowed {
            access.attach_to_new_plane(&plane.id, &allowed).await?;
        }

        Ok(plane)
    }

    /// Minting a client is a call to the identity provider, made inside this
    /// transaction. A failure there rolls the registration back, which is the
    /// answer that leaves the least behind: a data plane nothing can speak for
    /// is worse than one that was never registered.
    #[transactional(data_plane, deployment, fleet_audit)]
    async fn reissue_herald_credential(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
    ) -> Result<RegisteredDataPlane, CoreError> {
        DataPlaneServiceImpl::new(
            data_plane_repository,
            deployment_repository,
            self.heartbeat_window(),
            PlatformRightsPolicy::new(),
            self.herald_identities(),
            fleet_audit_repository,
        )
        .reissue_herald_credential(identity, dataplane_id)
        .await
    }

    /// Revoking the Herald's client is a call to the identity provider, made
    /// inside this transaction: if it fails the removal rolls back, so a data
    /// plane is never forgotten while its client can still authenticate.
    #[transactional(data_plane, deployment, fleet_audit)]
    async fn delete_dataplane(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
    ) -> Result<(), CoreError> {
        DataPlaneServiceImpl::new(
            data_plane_repository,
            deployment_repository,
            self.heartbeat_window(),
            PlatformRightsPolicy::new(),
            self.herald_identities(),
            fleet_audit_repository,
        )
        .delete_dataplane(identity, dataplane_id)
        .await
    }

    #[transactional(data_plane, deployment, fleet_audit)]
    async fn list_dataplanes(&self, identity: Identity) -> Result<Vec<DataPlane>, CoreError> {
        DataPlaneServiceImpl::new(
            data_plane_repository,
            deployment_repository,
            self.heartbeat_window(),
            PlatformRightsPolicy::new(),
            self.herald_identities(),
            fleet_audit_repository,
        )
        .list_dataplanes(identity)
        .await
    }

    #[transactional(data_plane, deployment, fleet_audit)]
    async fn list_all_dataplanes(&self) -> Result<Vec<DataPlane>, CoreError> {
        DataPlaneServiceImpl::new(
            data_plane_repository,
            deployment_repository,
            self.heartbeat_window(),
            PlatformRightsPolicy::new(),
            self.herald_identities(),
            fleet_audit_repository,
        )
        .list_all_dataplanes()
        .await
    }

    #[transactional(data_plane, deployment, fleet_audit)]
    async fn get_dataplane(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
    ) -> Result<DataPlane, CoreError> {
        DataPlaneServiceImpl::new(
            data_plane_repository,
            deployment_repository,
            self.heartbeat_window(),
            PlatformRightsPolicy::new(),
            self.herald_identities(),
            fleet_audit_repository,
        )
        .get_dataplane(identity, dataplane_id)
        .await
    }

    #[transactional(data_plane, deployment, fleet_audit)]
    async fn get_deployments_in_dataplane(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
        command: ListDataPlaneDeploymentsCommand,
    ) -> Result<Vec<Deployment>, CoreError> {
        DataPlaneServiceImpl::new(
            data_plane_repository,
            deployment_repository,
            self.heartbeat_window(),
            PlatformRightsPolicy::new(),
            self.herald_identities(),
            fleet_audit_repository,
        )
        .get_deployments_in_dataplane(identity, dataplane_id, command)
        .await
    }

    #[transactional(data_plane, deployment, fleet_audit)]
    async fn list_regions(&self, identity: Identity) -> Result<Vec<Region>, CoreError> {
        DataPlaneServiceImpl::new(
            data_plane_repository,
            deployment_repository,
            self.heartbeat_window(),
            PlatformRightsPolicy::new(),
            self.herald_identities(),
            fleet_audit_repository,
        )
        .list_regions(identity)
        .await
    }

    #[transactional(data_plane, deployment, fleet_audit, upgrade_run, action)]
    async fn report_outcome(
        &self,
        identity: Identity,
        command: ReportDeploymentOutcomeCommand,
    ) -> Result<bool, CoreError> {
        let deployment_id = command.deployment_id;
        let rolled_back = command.outcome == DeploymentOutcome::RolledBack;
        let upgrade_run_id = command.upgrade_run_id;
        let reason = command.reason.clone();

        let changed = DataPlaneServiceImpl::new(
            data_plane_repository,
            deployment_repository,
            self.heartbeat_window(),
            PlatformRightsPolicy::new(),
            self.herald_identities(),
            fleet_audit_repository,
        )
        .report_outcome(identity, command)
        .await?;

        let upgrades = UpgradeServiceImpl::new(
            PostgresDeploymentRepository::new(&tx),
            PostgresReleaseRepository::new(&tx),
            upgrade_run_repository,
            PostgresOrganisationRepository::new(&tx),
            AuthariePolicy::new(permissions_in(&tx)),
        );

        if rolled_back
            && upgrades
                .settle_rollback(
                    deployment_id,
                    upgrade_run_id,
                    reason.as_deref(),
                    chrono::Utc::now(),
                )
                .await?
        {
            return Ok(true);
        }

        if !changed {
            return Ok(false);
        }

        // A report that changed nothing says nothing about an upgrade either.
        // An upgrade of several versions moves one step at a time, and this is
        // where the next one starts: only once the data plane has reported the
        // last one running, which after the operator's health check means it
        // is actually serving.
        let progress = upgrades.advance_upgrade(deployment_id).await?;

        if let UpgradeProgress::NextStep {
            run_id,
            deployment,
            to,
        } = progress
        {
            // Same transaction as the status change, for the reason the first
            // step records one: an action that outlives a rolled-back write
            // would have Genesis apply a version the control plane never
            // committed to.
            ActionServiceImpl::new(action_repository)
                .record_action(RecordActionCommand::new(
                    deployment.id,
                    deployment.dataplane_id,
                    ActionType("deployment.upgrade".to_string()),
                    ActionTarget {
                        kind: TargetKind::Deployment,
                        id: deployment.id.0,
                    },
                    ActionPayload {
                        data: upgrade_step_payload(run_id, &deployment, &to),
                    },
                    ActionVersion(1),
                    ActionSource::System,
                ))
                .await?;
        }

        Ok(changed)
    }

    #[transactional(data_plane, deployment, fleet_audit)]
    async fn set_dataplane_service(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
        service: ServiceIntent,
    ) -> Result<DataPlane, CoreError> {
        DataPlaneServiceImpl::new(
            data_plane_repository,
            deployment_repository,
            self.heartbeat_window(),
            PlatformRightsPolicy::new(),
            self.herald_identities(),
            fleet_audit_repository,
        )
        .set_dataplane_service(identity, dataplane_id, service)
        .await
    }

    #[transactional(data_plane, deployment, fleet_audit)]
    async fn record_heartbeat(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
        operator_version: Option<autharie_domain::version::Version>,
        gateway_address: Option<String>,
    ) -> Result<Option<autharie_domain::dataplane::value_objects::DataPlaneAllocation>, CoreError>
    {
        DataPlaneServiceImpl::new(
            data_plane_repository,
            deployment_repository,
            self.heartbeat_window(),
            PlatformRightsPolicy::new(),
            self.herald_identities(),
            fleet_audit_repository,
        )
        .record_heartbeat(identity, dataplane_id, operator_version, gateway_address)
        .await
    }
}
