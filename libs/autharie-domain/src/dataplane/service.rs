use autharie_auth::Identity;
use chrono::{Duration, Utc};
use serde_json::json;

use crate::audit::AuditChange;
use crate::audit::fleet::{
    FleetAuditAction, FleetAuditEntry, FleetAuditEntryId, FleetTarget, ports::FleetAuditRepository,
    service::fleet_actor,
};
use crate::dataplane::blueprint::ClusterBlueprint;
use crate::dataplane::herald_identity::{RegisteredDataPlane, speaking_for};
use crate::dataplane::ports::{HeraldIdentityProvisioner, Removal};
use crate::deployments::DeploymentStatus;
use crate::generate_uuid_v7;
use crate::platform::{PlatformRight, ports::PlatformPolicy};
use crate::{
    CoreError,
    dataplane::{
        cloud_provider::Provider,
        entities::DataPlane,
        location::admit_build,
        ports::{DataPlaneRepository, DataPlaneService},
        value_objects::{
            BuildDataplaneCommand, Capacity, CreateDataplaneCommand, DataPlaneAllocation,
            DataPlaneId, DataPlaneStatus, ListDataPlaneDeploymentsCommand, PlatformBuilds, Region,
            ServiceIntent,
        },
    },
    deployments::{
        Deployment, DeploymentId,
        commands::{DeploymentOutcome, ReportDeploymentOutcomeCommand},
        ports::DeploymentRepository,
    },
    offers::Offer,
    version::Version,
};
use uuid::Uuid;

#[derive(Debug)]
pub struct DataPlaneServiceImpl<DP, D, P, I, F>
where
    DP: DataPlaneRepository,
    D: DeploymentRepository,
    P: PlatformPolicy,
    I: HeraldIdentityProvisioner,
    F: FleetAuditRepository,
{
    dataplane_repository: DP,
    deployment_repository: D,
    heartbeat_window: Duration,

    /// `None` when this installation has no realm administrator configured,
    /// and therefore cannot give a cluster an identity of its own.
    identities: Option<I>,

    /// Carried rather than checked by the caller, so there is no way to build
    /// this service and reach its methods without one. The same reason
    /// [`crate::deployments::service::DeploymentServiceImpl`] carries its own.
    policy: P,

    /// Where every act in this file that changes the fleet leaves a record.
    ///
    /// Held here rather than written one layer up, because the entry for a
    /// status change names what the status was before -- and this is the only
    /// place that still has it. A caller recording from outside would have to
    /// read the row a second time to find out, and a read that exists only for
    /// the trail is one a later refactor moves to the wrong side of the write.
    fleet_audit: F,

    platform_builds: PlatformBuilds,
}

impl<DP, D, P, I, F> DataPlaneServiceImpl<DP, D, P, I, F>
where
    DP: DataPlaneRepository,
    D: DeploymentRepository,
    P: PlatformPolicy,
    I: HeraldIdentityProvisioner,
    F: FleetAuditRepository,
{
    pub fn new(
        dataplane_repository: DP,
        deployment_repository: D,
        heartbeat_window: Duration,
        policy: P,
        identities: Option<I>,
        fleet_audit: F,
    ) -> Self {
        Self {
            dataplane_repository,
            deployment_repository,
            heartbeat_window,
            policy,
            identities,
            fleet_audit,
            platform_builds: PlatformBuilds::Unavailable,
        }
    }

    pub fn with_platform_builds(mut self, platform_builds: PlatformBuilds) -> Self {
        self.platform_builds = platform_builds;
        self
    }

    /// Writes one entry against a cluster.
    ///
    /// After the change is saved, never before: an entry for a write that then
    /// failed would be the trail asserting something that did not happen. Both
    /// run inside the caller's transaction, so the pair is all or nothing.
    async fn record(
        &self,
        identity: &Identity,
        action: FleetAuditAction,
        dataplane_id: DataPlaneId,
        change: Option<AuditChange>,
    ) -> Result<(), CoreError> {
        self.fleet_audit
            .append(FleetAuditEntry::record(
                FleetAuditEntryId(generate_uuid_v7()),
                fleet_actor(identity),
                action,
                FleetTarget::DataPlane { id: dataplane_id },
                change,
                Utc::now(),
            ))
            .await
    }

    /// Gives a data plane an identity of its own and records what it is.
    ///
    /// The binding is saved before the secret is handed out. A secret whose
    /// binding failed to save is one the cluster would authenticate with and
    /// the control plane would not recognise -- which reads, from the
    /// operator's side, as a credential that simply does not work.
    async fn mint_identity(&self, dataplane: &mut DataPlane) -> Result<Option<String>, CoreError> {
        let Some(identities) = self.identities.as_ref() else {
            return Ok(None);
        };

        let minted = identities.mint(dataplane.id).await?;
        dataplane.herald = Some(minted.binding);
        self.dataplane_repository.save(dataplane).await?;

        Ok(Some(minted.secret))
    }

    pub fn heartbeat_window(&self) -> Duration {
        self.heartbeat_window
    }
}

impl<DP, D, P, I, F> DataPlaneService for DataPlaneServiceImpl<DP, D, P, I, F>
where
    DP: DataPlaneRepository,
    D: DeploymentRepository,
    P: PlatformPolicy,
    I: HeraldIdentityProvisioner,
    F: FleetAuditRepository,
{
    async fn create_dataplane(
        &self,
        identity: Identity,
        command: CreateDataplaneCommand,
    ) -> Result<RegisteredDataPlane, CoreError> {
        // Changing the fleet, not reading it. Somebody who may see which
        // clusters exist is not thereby somebody who may add one.
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let mut dataplane = DataPlane::new(command.allocation, command.region, command.capacity);
        dataplane.provider = command.provider.unwrap_or(Provider::Scaleway);
        self.dataplane_repository.save(&dataplane).await?;

        let herald_secret = self.mint_identity(&mut dataplane).await?;

        // No change recorded: there is no before. The entry says a cluster
        // exists and who brought it, which is the whole of what happened.
        self.record(
            &identity,
            FleetAuditAction::DataPlaneRegistered,
            dataplane.id,
            None,
        )
        .await?;

        Ok(RegisteredDataPlane {
            dataplane,
            herald_secret,
        })
    }

    async fn build_dataplane(
        &self,
        identity: Identity,
        command: BuildDataplaneCommand,
    ) -> Result<DataPlane, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let PlatformBuilds::Available(shapes) = &self.platform_builds else {
            return Err(CoreError::ProvisioningUnavailable {
                reason: "platform clusters are not configured on this installation".to_string(),
            });
        };

        if command.blueprint != ClusterBlueprint::Launch {
            return Err(CoreError::BlueprintNotShared {
                blueprint: command.blueprint.to_string(),
            });
        }

        let capacity = Capacity::new(1, 1, 1)?.with_max_deployments(command.max_deployments)?;
        let shape = command.shape.unwrap_or_else(|| shapes.launch.clone());
        shapes.limits.admit(&shape)?;
        let location = self
            .dataplane_repository
            .location_use(Provider::Scaleway, &command.region)
            .await?;
        admit_build(
            location.as_ref(),
            &command.region,
            ClusterBlueprint::Launch,
            Offer::Launch,
        )?;
        shapes.limits.admit_in_fleet(
            self.dataplane_repository.nodes_in_use().await?,
            shape.max_nodes,
        )?;

        let dataplane = DataPlane::to_build(
            DataPlaneAllocation::Shared,
            command.region,
            capacity,
            ClusterBlueprint::Launch,
            shape,
        );
        self.dataplane_repository.save(&dataplane).await?;

        self.record(
            &identity,
            FleetAuditAction::DataPlaneBuildRequested,
            dataplane.id,
            None,
        )
        .await?;

        Ok(dataplane)
    }

    async fn set_dataplane_service(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
        service: ServiceIntent,
    ) -> Result<DataPlane, CoreError> {
        // Changing what the fleet will accept, not reading it. The same right
        // that registers a cluster is the one that stops work going to it.
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let mut dataplane = self
            .dataplane_repository
            .find_by_id(&dataplane_id)
            .await?
            .ok_or(CoreError::DataPlaneNotFound { id: dataplane_id })?;

        let before = dataplane.status;

        match service {
            ServiceIntent::Draining => dataplane.drain(),
            ServiceIntent::Disabled => dataplane.disable(),
            ServiceIntent::InService => dataplane.return_to_service()?,
        }

        self.dataplane_repository.save(&dataplane).await?;

        // The intent rather than the resulting status. `InService` lands on
        // `Provisioning` and waits for a heartbeat, so an entry named after
        // where it landed would read as though somebody had set a cluster
        // provisioning -- which nobody can. The change beside it says where it
        // actually went.
        let action = match service {
            ServiceIntent::Draining => FleetAuditAction::DataPlaneDrained,
            ServiceIntent::Disabled => FleetAuditAction::DataPlaneDisabled,
            ServiceIntent::InService => FleetAuditAction::DataPlaneReturnedToService,
        };

        self.record(
            &identity,
            action,
            dataplane.id,
            Some(AuditChange::new(
                json!({ "status": before.to_string() }),
                json!({ "status": dataplane.status.to_string() }),
            )?),
        )
        .await?;

        Ok(dataplane)
    }

    async fn delete_dataplane(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
    ) -> Result<(), CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let dataplane = self
            .dataplane_repository
            .find_by_id(&dataplane_id)
            .await?
            .ok_or(CoreError::DataPlaneNotFound { id: dataplane_id })?;

        dataplane.ensure_removable()?;

        let (retained, live): (Vec<_>, Vec<_>) = self
            .deployment_repository
            .list_by_dataplane(&dataplane_id)
            .await?
            .into_iter()
            .partition(|deployment| deployment.status == DeploymentStatus::Deleted);
        let still_hosted = live.len();
        if still_hosted > 0 {
            return Err(CoreError::DataPlaneCannotBeRemoved {
                id: dataplane_id,
                reason: format!("{still_hosted} deployment(s) still live on it"),
            });
        }
        // Their rows would go with the plane, and with them the way back to
        // their archives, for the customer and for the purge.
        if !retained.is_empty() {
            return Err(CoreError::DataPlaneCannotBeRemoved {
                id: dataplane_id,
                reason: format!(
                    "{} deleted deployment(s) can still be restored, try again once they are purged",
                    retained.len()
                ),
            });
        }

        match self.dataplane_repository.remove(&dataplane_id).await? {
            Removal::Removed => {}
            Removal::InfrastructureRemains => {
                return Err(CoreError::DataPlaneCannotBeRemoved {
                    id: dataplane_id,
                    reason: "its infrastructure in the customer's account is not released yet, \
                             try again once it is"
                        .to_string(),
                });
            }
        }

        if let (Some(identities), Some(_)) = (self.identities.as_ref(), dataplane.herald.as_ref()) {
            identities.revoke(dataplane_id).await?;
        }

        self.record(
            &identity,
            FleetAuditAction::DataPlaneRemoved,
            dataplane_id,
            Some(AuditChange::new(
                json!({ "status": dataplane.status.to_string() }),
                json!({ "status": "removed" }),
            )?),
        )
        .await
    }

    async fn reissue_herald_credential(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
    ) -> Result<RegisteredDataPlane, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let mut dataplane = self
            .dataplane_repository
            .find_by_id(&dataplane_id)
            .await?
            .ok_or(CoreError::DataPlaneNotFound { id: dataplane_id })?;

        let herald_secret = self.mint_identity(&mut dataplane).await?;

        // Nothing about the change is recorded, and nothing may be: the two
        // sides are the old secret and the new one. `AuditChange` would refuse
        // them by name, which is the backstop working rather than an obstacle
        // -- what matters here is that somebody re-issued, when, and against
        // which cluster.
        self.record(
            &identity,
            FleetAuditAction::DataPlaneCredentialReissued,
            dataplane.id,
            None,
        )
        .await?;

        Ok(RegisteredDataPlane {
            dataplane,
            herald_secret,
        })
    }

    async fn list_dataplanes(&self, identity: Identity) -> Result<Vec<DataPlane>, CoreError> {
        self.policy
            .require(identity, PlatformRight::ViewEstate)
            .await?;

        self.dataplane_repository.list_all().await
    }

    async fn get_dataplane(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
    ) -> Result<DataPlane, CoreError> {
        self.policy
            .require(identity, PlatformRight::ViewEstate)
            .await?;

        let dataplane = self
            .dataplane_repository
            .find_by_id(&dataplane_id)
            .await?
            .ok_or(CoreError::DataPlaneNotFound { id: dataplane_id })?;

        Ok(dataplane)
    }

    async fn get_deployments_in_dataplane(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
        command: ListDataPlaneDeploymentsCommand,
    ) -> Result<Vec<Deployment>, CoreError> {
        // Herald reads this for the data plane it serves; an operator reads it
        // to see what is placed where. A customer has no business here.
        //
        // The Herald path first, and it must be *this* data plane's: a cluster
        // reading another's deployments learns what somebody else runs, which
        // is the same leak the platform listing exists to gate.
        match speaking_for(&self.dataplane_repository, &identity).await {
            Ok(speaking) => speaking.is(dataplane_id)?,
            Err(_) => {
                self.policy
                    .require(identity.clone(), PlatformRight::ViewEstate)
                    .await?
            }
        }

        let mut deployments = self
            .deployment_repository
            .list_by_dataplane(&dataplane_id)
            .await?;

        deployments.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.0.cmp(&a.id.0))
        });

        let mut shard_deployments: Vec<Deployment> = deployments
            .into_iter()
            .filter(|deployment| {
                (deployment.id.0.as_u128() % command.shard_count as u128) as usize
                    == command.shard_index
            })
            .collect();

        if let Some(cursor) = command.cursor {
            let cursor_id = Uuid::parse_str(&cursor)
                .map(DeploymentId)
                .map_err(|_| CoreError::InternalError("Invalid cursor format".to_string()))?;
            let offset = shard_deployments
                .iter()
                .position(|deployment| deployment.id == cursor_id)
                .map(|index| index + 1)
                .unwrap_or(shard_deployments.len());
            shard_deployments = shard_deployments.into_iter().skip(offset).collect();
        }

        Ok(shard_deployments.into_iter().take(command.limit).collect())
    }

    async fn list_regions(&self, _identity: Identity) -> Result<Vec<Region>, CoreError> {
        let dataplanes = self.dataplane_repository.list_all().await?;

        let mut regions: Vec<Region> = dataplanes
            .into_iter()
            .filter(|dataplane| {
                !matches!(
                    dataplane.status,
                    DataPlaneStatus::Disabled | DataPlaneStatus::Failed
                )
            })
            .map(|dataplane| dataplane.region)
            .collect();

        regions.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        regions.dedup();

        Ok(regions)
    }

    async fn list_all_dataplanes(&self) -> Result<Vec<DataPlane>, CoreError> {
        self.dataplane_repository.list_all().await
    }

    async fn report_outcome(
        &self,
        identity: Identity,
        command: ReportDeploymentOutcomeCommand,
    ) -> Result<bool, CoreError> {
        let speaking = speaking_for(&self.dataplane_repository, &identity).await?;

        let Some(mut deployment) = self
            .deployment_repository
            .get_for_update(command.deployment_id)
            .await?
        else {
            // Unknown rather than failed: a report can outlive the row it
            // describes, and answering with an error would have the data plane
            // retry for ever.
            return Ok(false);
        };

        // Against the credential, not against the request. Both sides of this
        // used to come from the caller, so it caught a misconfigured Herald
        // and nothing else.
        speaking.is(deployment.dataplane_id)?;

        // A rollback is settled by the upgrade it belongs to, which needs the
        // run: this only establishes that the caller may speak for it.
        let now = Utc::now();
        let changed = match command.outcome {
            DeploymentOutcome::Deleted => deployment.confirm_deletion(now),
            DeploymentOutcome::Running => {
                deployment.confirm_running(now, command.observed_version.clone())
            }
            DeploymentOutcome::Failed => deployment.confirm_failed(now, command.reason.clone()),
            DeploymentOutcome::RolledBack => {
                deployment.status != DeploymentStatus::Upgrading
                    && deployment.confirm_running(now, command.observed_version.clone())
            }
        };

        let deployment_id = deployment.id;
        let ran = matches!(
            command.outcome,
            DeploymentOutcome::Running | DeploymentOutcome::RolledBack
        ) && !matches!(
            deployment.status,
            DeploymentStatus::Deleting | DeploymentStatus::Deleted
        );

        if changed {
            self.deployment_repository.update(deployment).await?;
        }
        if ran {
            // A report that moves nothing comes from a deployment that was
            // already running, for how long it does not say.
            self.deployment_repository
                .record_first_run(&deployment_id, changed.then_some(now))
                .await?;
        }

        Ok(changed)
    }

    async fn record_heartbeat(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
        operator_version: Option<Version>,
        gateway_address: Option<String>,
    ) -> Result<Option<DataPlaneAllocation>, CoreError> {
        let speaking = speaking_for(&self.dataplane_repository, &identity).await?;

        // A heartbeat for somebody else's cluster would keep a dead one
        // receiving deployments.
        speaking.is(dataplane_id)?;

        let recorded = self
            .dataplane_repository
            .touch_last_seen(&dataplane_id, Utc::now(), operator_version, gateway_address)
            .await?;

        Ok(recorded.then(|| speaking.allocation()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::fleet::fixtures::Recording;
    use crate::dataplane::blueprint::ClusterBlueprint;
    use crate::dataplane::herald_identity::NoIdentities;
    use crate::dataplane::ports::Removal;
    use crate::dataplane::shape::{ClusterShape, PlatformShapes, ShapeError, ShapeLimits};
    use crate::dataplane::value_objects::DataPlaneAllocation;
    use crate::platform::fixtures::Granting;
    use crate::{
        dataplane::ports::MockDataPlaneRepository,
        deployments::{
            DeploymentKind, DeploymentName, DeploymentStatus, ports::MockDeploymentRepository,
        },
        organisation::OrganisationId,
        user::UserId,
    };
    use chrono::{TimeZone, Utc};
    use std::sync::{Arc, Mutex};

    fn deployment_with_id(id: Uuid, created_at: chrono::DateTime<Utc>) -> Deployment {
        Deployment {
            topology: Default::default(),
            id: DeploymentId(id),
            organisation_id: OrganisationId(Uuid::new_v4()),
            dataplane_id: DataPlaneId(Uuid::new_v4()),
            name: DeploymentName("deployment".to_string()),
            resources: crate::dataplane::value_objects::DeploymentResources::DEFAULT,
            kind: DeploymentKind::Ferriskey,
            version: crate::version::Version::new(1, 0, 0),
            status: DeploymentStatus::Successful,
            namespace: "ns".to_string(),
            environment: crate::deployments::environment::Environment::Development,
            offer: None,
            restored_from: None,
            created_by: UserId(Uuid::new_v4()),
            created_at,
            updated_at: created_at,
            deployed_at: None,
            deleted_at: None,
            auto_upgrade: Default::default(),
            maintenance_window: None,
            network_access: crate::deployments::network::NetworkAccess::Open,
            last_verified_restore_at: None,
            last_restore_drill_seconds: None,
            log_shipping_enabled: false,
            failure_reason: None,
            iam_settings: Default::default(),
            distribution: Default::default(),
        }
    }

    /// The whole point of splitting the right. Before this, anybody who could
    /// look at the fleet could also add to it -- and after #238, take a backup
    /// of any tenant.
    #[tokio::test]
    async fn seeing_the_fleet_is_not_permission_to_change_it() {
        let service = DataPlaneServiceImpl::new(
            MockDataPlaneRepository::new(),
            MockDeploymentRepository::new(),
            Duration::seconds(90),
            Granting::only(crate::platform::PlatformRight::ViewEstate),
            None::<NoIdentities>,
            Recording::new(),
        );

        let refused = service
            .create_dataplane(
                identity("somebody"),
                CreateDataplaneCommand {
                    provider: None,
                    allocation: DataPlaneAllocation::Shared,
                    region: Region::new("fr-par"),
                    capacity: Capacity::new(1000, 1024, 10).unwrap(),
                },
            )
            .await
            .expect_err("a reader registered a data plane");

        let CoreError::MissingPlatformRight { right } = refused else {
            panic!("the refusal did not name a right: {refused}");
        };
        assert_eq!(right, "operate_fleet");
    }

    /// The other side of the same rule: the right that is granted is the right
    /// that works. Without this, the test above would pass on a service that
    /// refuses everybody.
    #[tokio::test]
    async fn the_fleet_right_registers_a_data_plane() {
        let mut dataplanes = MockDataPlaneRepository::new();
        dataplanes
            .expect_save()
            .times(1)
            .returning(|_| Box::pin(async { Ok(()) }));

        let registered = DataPlaneServiceImpl::new(
            dataplanes,
            MockDeploymentRepository::new(),
            Duration::seconds(90),
            Granting::only(crate::platform::PlatformRight::OperateFleet),
            None::<NoIdentities>,
            Recording::new(),
        )
        .create_dataplane(
            identity("somebody"),
            CreateDataplaneCommand {
                provider: None,
                allocation: DataPlaneAllocation::Shared,
                region: Region::new("fr-par"),
                capacity: Capacity::new(1000, 1024, 10).unwrap(),
            },
        )
        .await;

        assert!(registered.is_ok(), "{registered:?}");
    }

    fn plane(status: DataPlaneStatus, last_seen_at: Option<chrono::DateTime<Utc>>) -> DataPlane {
        DataPlane {
            blueprint: None,
            egress_address: None,
            shape: None,
            pending_shape: None,
            reshape_failure: None,
            provider: crate::dataplane::cloud_provider::Provider::Scaleway,
            id: DataPlaneId(Uuid::new_v4()),
            allocation: DataPlaneAllocation::Shared,
            region: Region::new("fr-par"),
            status,
            capacity: Capacity::new(1000, 1024, 10).unwrap(),
            last_seen_at,
            created_at: Utc::now(),
            herald: None,
            operator_version: None,
            gateway_address: None,
            failure_reason: None,
        }
    }

    /// Saved through the repository, so the test sees what was written rather
    /// than what the service happened to return.
    fn holding(existing: DataPlane) -> (MockDataPlaneRepository, Arc<Mutex<Vec<DataPlane>>>) {
        let written: Arc<Mutex<Vec<DataPlane>>> = Arc::new(Mutex::new(Vec::new()));

        let mut dataplanes = MockDataPlaneRepository::new();
        let found = existing.clone();
        dataplanes.expect_find_by_id().returning(move |_| {
            let found = found.clone();
            Box::pin(async move { Ok(Some(found)) })
        });

        let kept = Arc::clone(&written);
        dataplanes.expect_save().returning(move |dataplane| {
            kept.lock().expect("the writes").push(dataplane.clone());
            Box::pin(async { Ok(()) })
        });
        dataplanes
            .expect_nodes_in_use()
            .returning(|| Box::pin(async { Ok(0) }));
        dataplanes
            .expect_location_use()
            .returning(|_, region| Box::pin(open_location(region.clone(), None, 0)));

        (dataplanes, written)
    }

    fn fleet(
        dataplanes: MockDataPlaneRepository,
        granting: Granting,
    ) -> DataPlaneServiceImpl<
        MockDataPlaneRepository,
        MockDeploymentRepository,
        Granting,
        NoIdentities,
        Recording,
    > {
        DataPlaneServiceImpl::new(
            dataplanes,
            MockDeploymentRepository::new(),
            Duration::seconds(90),
            granting,
            None::<NoIdentities>,
            Recording::new(),
        )
    }

    /// The same fleet, with a handle on what it recorded.
    ///
    /// Separate from [`fleet`] rather than replacing it: most tests here are
    /// about the act, and threading a recorder through all of them would make
    /// every one of them read as a test about the trail.
    fn fleet_recording(
        dataplanes: MockDataPlaneRepository,
        granting: Granting,
    ) -> (
        DataPlaneServiceImpl<
            MockDataPlaneRepository,
            MockDeploymentRepository,
            Granting,
            NoIdentities,
            Recording,
        >,
        Recording,
    ) {
        let recorded = Recording::new();
        let service = DataPlaneServiceImpl::new(
            dataplanes,
            MockDeploymentRepository::new(),
            Duration::seconds(90),
            granting,
            None::<NoIdentities>,
            recorded.clone(),
        );

        (service, recorded)
    }

    #[tokio::test]
    async fn an_operator_drains_a_data_plane() {
        let (dataplanes, written) = holding(plane(DataPlaneStatus::Active, Some(Utc::now())));

        let drained = fleet(
            dataplanes,
            Granting::only(crate::platform::PlatformRight::OperateFleet),
        )
        .set_dataplane_service(
            identity("somebody"),
            DataPlaneId(Uuid::new_v4()),
            ServiceIntent::Draining,
        )
        .await
        .expect("drained");

        assert_eq!(drained.status, DataPlaneStatus::Draining);
        assert_eq!(
            written.lock().expect("the writes")[0].status,
            DataPlaneStatus::Draining,
            "and it was written, not only returned"
        );
    }

    /// Disabling a cluster is one of the two acts that take a customer's
    /// deployment offline without touching the deployment. Before this, it
    /// left no trace at all, so the only account of the outage was somebody's
    /// memory.
    #[tokio::test]
    async fn taking_a_cluster_out_of_service_says_who_did_it_and_what_it_was_before() {
        // The entry names the cluster that was changed, read off the row --
        // not the id the caller passed, which is what a trail written from
        // the request rather than from the write would record.
        let existing = plane(DataPlaneStatus::Active, Some(Utc::now()));
        let id = existing.id;
        let (dataplanes, _) = holding(existing);
        let (service, recorded) = fleet_recording(
            dataplanes,
            Granting::only(crate::platform::PlatformRight::OperateFleet),
        );

        service
            .set_dataplane_service(identity("herald-ops"), id, ServiceIntent::Disabled)
            .await
            .expect("disabled");

        let entry = recorded.only();
        assert_eq!(entry.action, FleetAuditAction::DataPlaneDisabled);
        assert_eq!(entry.target, FleetTarget::DataPlane { id });
        assert_eq!(
            entry.actor,
            crate::audit::fleet::FleetActor::Api {
                client_id: "herald-ops".to_string()
            }
        );

        let change = entry.change.expect("a status change");
        assert_eq!(change.before(), &json!({ "status": "active" }));
        assert_eq!(change.after(), &json!({ "status": "disabled" }));
    }

    /// The entry is named for what the operator asked, and the change beside
    /// it says where the cluster actually went. Naming it after the landing
    /// would read as though somebody had set a cluster provisioning, which
    /// nobody can.
    #[tokio::test]
    async fn returning_to_service_is_named_for_the_intent_and_records_the_landing() {
        let (dataplanes, _) = holding(plane(DataPlaneStatus::Disabled, None));
        let (service, recorded) = fleet_recording(
            dataplanes,
            Granting::only(crate::platform::PlatformRight::OperateFleet),
        );

        service
            .set_dataplane_service(
                identity("somebody"),
                DataPlaneId(Uuid::new_v4()),
                ServiceIntent::InService,
            )
            .await
            .expect("back");

        let entry = recorded.only();
        assert_eq!(entry.action, FleetAuditAction::DataPlaneReturnedToService);

        let change = entry.change.expect("a status change");
        assert_eq!(change.before(), &json!({ "status": "disabled" }));
        assert_eq!(change.after(), &json!({ "status": "provisioning" }));
    }

    fn builder(
        dataplanes: MockDataPlaneRepository,
        granting: Granting,
        builds: PlatformBuilds,
    ) -> (
        DataPlaneServiceImpl<
            MockDataPlaneRepository,
            MockDeploymentRepository,
            Granting,
            NoIdentities,
            Recording,
        >,
        Recording,
    ) {
        let recorded = Recording::new();
        let service = DataPlaneServiceImpl::new(
            dataplanes,
            MockDeploymentRepository::new(),
            Duration::seconds(90),
            granting,
            Some(NoIdentities),
            recorded.clone(),
        )
        .with_platform_builds(builds);

        (service, recorded)
    }

    fn build_command(blueprint: ClusterBlueprint, max_deployments: u32) -> BuildDataplaneCommand {
        BuildDataplaneCommand {
            blueprint,
            region: Region::new("fr-par"),
            max_deployments,
            shape: None,
            organisation_ids: None,
        }
    }

    fn shape(node_type: &str, min_nodes: u32, max_nodes: u32, volume_gib: u32) -> ClusterShape {
        ClusterShape::new(node_type, min_nodes, max_nodes, volume_gib).expect("a shape")
    }

    fn shapes() -> PlatformShapes {
        PlatformShapes::new(
            ShapeLimits {
                node_types: vec!["DEV1-M".to_string(), "DEV1-L".to_string()],
                min_nodes: 1,
                max_nodes: 3,
                max_volume_gib: 100,
                fleet_max_nodes: 6,
            },
            shape("DEV1-M", 1, 3, 100),
            shape("DEV1-M", 2, 2, 40),
            shape("DEV1-M", 1, 1, 20),
        )
        .expect("defaults within the limits")
    }

    fn available() -> PlatformBuilds {
        PlatformBuilds::Available(shapes())
    }

    async fn open_location(
        region: Region,
        max_clusters: Option<u32>,
        clusters_in_use: u32,
    ) -> Result<Option<crate::dataplane::location::LocationUse>, CoreError> {
        Ok(Some(crate::dataplane::location::LocationUse {
            location: crate::dataplane::location::PlatformLocation {
                provider: crate::dataplane::cloud_provider::Provider::Scaleway,
                region,
                open: true,
                max_clusters,
            },
            clusters_in_use,
        }))
    }

    async fn building_with(
        in_use: u32,
        command: BuildDataplaneCommand,
    ) -> (Result<DataPlane, CoreError>, Arc<Mutex<Vec<DataPlane>>>) {
        building_in(in_use, None, command).await
    }

    async fn building_in(
        in_use: u32,
        cap: Option<(u32, u32)>,
        command: BuildDataplaneCommand,
    ) -> (Result<DataPlane, CoreError>, Arc<Mutex<Vec<DataPlane>>>) {
        let written: Arc<Mutex<Vec<DataPlane>>> = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&written);
        let mut dataplanes = MockDataPlaneRepository::new();
        dataplanes.expect_save().returning(move |dataplane| {
            kept.lock().expect("the writes").push(dataplane.clone());
            Box::pin(async { Ok(()) })
        });
        dataplanes
            .expect_nodes_in_use()
            .returning(move || Box::pin(async move { Ok(in_use) }));
        dataplanes
            .expect_location_use()
            .returning(move |_, region| {
                let (max_clusters, held) = cap.map_or((None, 0), |(max, held)| (Some(max), held));
                Box::pin(open_location(region.clone(), max_clusters, held))
            });
        let (service, _) = builder(dataplanes, operating(), available());

        let built = service.build_dataplane(identity("somebody"), command).await;

        (built, written)
    }

    /// @spec-capacity-9
    #[tokio::test]
    async fn a_launch_build_in_a_full_location_is_refused_and_writes_nothing() {
        let (built, written) =
            building_in(0, Some((2, 2)), build_command(ClusterBlueprint::Launch, 50)).await;

        assert!(matches!(
            built.expect_err("the location is full"),
            CoreError::OfferOutOfStock {
                offer: crate::offers::Offer::Launch
            }
        ));
        assert!(written.lock().expect("the writes").is_empty());
    }

    /// @spec-capacity-9
    #[tokio::test]
    async fn a_launch_build_in_a_location_with_room_is_requested() {
        let (built, written) =
            building_in(0, Some((2, 1)), build_command(ClusterBlueprint::Launch, 50)).await;

        built.expect("requested");
        assert_eq!(written.lock().expect("the writes").len(), 1);
    }

    /// @spec-shape-1
    #[tokio::test]
    async fn a_build_with_no_shape_gets_the_launch_default() {
        let (built, written) = building_with(0, build_command(ClusterBlueprint::Launch, 50)).await;

        let built = built.expect("requested");
        assert_eq!(built.shape, Some(shape("DEV1-M", 1, 3, 100)));
        assert_eq!(
            written.lock().expect("the writes")[0].shape,
            Some(shape("DEV1-M", 1, 3, 100))
        );
    }

    /// @spec-shape-2
    #[tokio::test]
    async fn a_build_with_a_shape_within_the_limits_carries_it() {
        let asked = shape("DEV1-L", 1, 2, 50);
        let command = BuildDataplaneCommand {
            shape: Some(asked.clone()),
            ..build_command(ClusterBlueprint::Launch, 50)
        };

        let (built, _) = building_with(0, command).await;

        assert_eq!(built.expect("requested").shape, Some(asked));
    }

    /// @spec-shape-3
    #[tokio::test]
    async fn a_build_outside_the_limits_is_refused_and_writes_nothing() {
        for (asked, field) in [
            (shape("GP1-S", 1, 2, 50), "node_type"),
            (shape("DEV1-M", 1, 4, 50), "max_nodes"),
            (shape("DEV1-M", 1, 2, 200), "volume_gib"),
        ] {
            let command = BuildDataplaneCommand {
                shape: Some(asked),
                ..build_command(ClusterBlueprint::Launch, 50)
            };

            let (built, written) = building_with(0, command).await;

            let refused = built.expect_err("outside the limits");
            assert!(
                matches!(refused, CoreError::Shape(ref error) if error.to_string().contains(field)),
                "{refused}"
            );
            assert!(written.lock().expect("the writes").is_empty());
        }
    }

    /// @spec-shape-4
    #[tokio::test]
    async fn a_build_past_the_fleet_cap_is_refused_and_writes_nothing() {
        let command = BuildDataplaneCommand {
            shape: Some(shape("DEV1-M", 1, 2, 50)),
            ..build_command(ClusterBlueprint::Launch, 50)
        };

        let (built, written) = building_with(5, command).await;

        assert!(matches!(
            built.expect_err("past the cap"),
            CoreError::Shape(ShapeError::FleetCapReached {
                cap: 6,
                in_use: 5,
                adding: 2
            })
        ),);
        assert!(written.lock().expect("the writes").is_empty());
    }

    fn operating() -> Granting {
        Granting::only(crate::platform::PlatformRight::OperateFleet)
    }

    /// @spec-offers-10
    #[tokio::test]
    async fn an_operator_asking_for_a_launch_plane_saves_one_to_build_and_records_it() {
        let (dataplanes, written) = holding(plane(DataPlaneStatus::Active, None));
        let (service, recorded) = builder(dataplanes, operating(), available());

        let built = service
            .build_dataplane(
                identity("somebody"),
                build_command(ClusterBlueprint::Launch, 50),
            )
            .await
            .expect("requested");

        assert_eq!(built.allocation, DataPlaneAllocation::Shared);
        assert_eq!(built.status, DataPlaneStatus::Provisioning);
        assert_eq!(built.blueprint, Some(ClusterBlueprint::Launch));
        assert_eq!(built.capacity.max_deployments(), Some(50));
        assert_eq!(built.herald, None);

        let saved = written.lock().expect("the writes");
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].id, built.id);
        assert_eq!(saved[0].blueprint, Some(ClusterBlueprint::Launch));

        let entry = recorded.only();
        assert_eq!(entry.action, FleetAuditAction::DataPlaneBuildRequested);
        assert_eq!(entry.target, FleetTarget::DataPlane { id: built.id });
    }

    /// @spec-offers-10
    #[tokio::test]
    async fn asking_for_a_build_without_the_fleet_right_saves_nothing() {
        let mut dataplanes = MockDataPlaneRepository::new();
        dataplanes.expect_save().never();
        let (service, recorded) = builder(
            dataplanes,
            Granting::only(crate::platform::PlatformRight::ViewEstate),
            available(),
        );

        let refused = service
            .build_dataplane(
                identity("somebody"),
                build_command(ClusterBlueprint::Launch, 50),
            )
            .await
            .expect_err("a reader asked for a build");

        let CoreError::MissingPlatformRight { right } = refused else {
            panic!("the refusal did not name a right: {refused}");
        };
        assert_eq!(right, "operate_fleet");
        assert!(recorded.entries().is_empty());
    }

    /// @spec-offers-11
    #[tokio::test]
    async fn asking_for_a_build_without_platform_clusters_is_refused_and_writes_nothing() {
        let mut dataplanes = MockDataPlaneRepository::new();
        dataplanes.expect_save().never();
        let (service, recorded) = builder(dataplanes, operating(), PlatformBuilds::Unavailable);

        let refused = service
            .build_dataplane(
                identity("somebody"),
                build_command(ClusterBlueprint::Launch, 50),
            )
            .await
            .expect_err("no platform account");

        assert!(
            matches!(refused, CoreError::ProvisioningUnavailable { .. }),
            "{refused}"
        );
        assert!(recorded.entries().is_empty());
    }

    #[tokio::test]
    async fn a_starter_cluster_cannot_be_built_as_a_shared_plane() {
        let mut dataplanes = MockDataPlaneRepository::new();
        dataplanes.expect_save().never();
        let (service, recorded) = builder(dataplanes, operating(), available());

        let refused = service
            .build_dataplane(
                identity("somebody"),
                build_command(ClusterBlueprint::Starter, 50),
            )
            .await
            .expect_err("starter is not shared");

        assert!(
            matches!(&refused, CoreError::BlueprintNotShared { blueprint } if blueprint == "starter"),
            "{refused}"
        );
        assert!(recorded.entries().is_empty());
    }

    #[tokio::test]
    async fn a_plane_bounded_to_no_deployments_is_refused() {
        let mut dataplanes = MockDataPlaneRepository::new();
        dataplanes.expect_save().never();
        let (service, recorded) = builder(dataplanes, operating(), available());

        let refused = service
            .build_dataplane(
                identity("somebody"),
                build_command(ClusterBlueprint::Launch, 0),
            )
            .await
            .expect_err("zero deployments");

        assert!(
            matches!(refused, CoreError::InvalidDataPlaneCapacity),
            "{refused}"
        );
        assert!(recorded.entries().is_empty());
    }

    #[tokio::test]
    async fn registering_a_cluster_leaves_a_record_naming_it() {
        let mut dataplanes = MockDataPlaneRepository::new();
        dataplanes
            .expect_save()
            .returning(|_| Box::pin(async { Ok(()) }));

        let (service, recorded) = fleet_recording(
            dataplanes,
            Granting::only(crate::platform::PlatformRight::OperateFleet),
        );

        let registered = service
            .create_dataplane(
                identity("somebody"),
                CreateDataplaneCommand {
                    provider: None,
                    allocation: DataPlaneAllocation::Shared,
                    region: Region::new("fr-par"),
                    capacity: Capacity::new(1000, 1024, 10).unwrap(),
                },
            )
            .await
            .expect("registered");

        let entry = recorded.only();
        assert_eq!(entry.action, FleetAuditAction::DataPlaneRegistered);
        assert_eq!(
            entry.target,
            FleetTarget::DataPlane {
                id: registered.dataplane.id
            }
        );
        assert!(
            entry.change.is_none(),
            "a registration has no before to record"
        );
    }

    /// Re-issuing is recorded, and the two secrets are not. `AuditChange`
    /// would refuse them by name anyway; passing no change is that rule held
    /// rather than tested against.
    #[tokio::test]
    async fn re_issuing_a_credential_is_recorded_without_either_secret() {
        let (dataplanes, _) = holding(plane(DataPlaneStatus::Active, Some(Utc::now())));
        let (service, recorded) = fleet_recording(
            dataplanes,
            Granting::only(crate::platform::PlatformRight::OperateFleet),
        );

        service
            .reissue_herald_credential(identity("somebody"), DataPlaneId(Uuid::new_v4()))
            .await
            .expect("re-issued");

        let entry = recorded.only();
        assert_eq!(entry.action, FleetAuditAction::DataPlaneCredentialReissued);
        assert!(entry.change.is_none());
    }

    /// An attempt is not an act. A trail that recorded refusals would put a
    /// line saying a cluster was disabled next to a cluster that never was,
    /// and the line somebody reads during an incident is the one that has to
    /// be true.
    #[tokio::test]
    async fn an_act_that_was_refused_records_nothing() {
        let (dataplanes, _) = holding(plane(DataPlaneStatus::Active, Some(Utc::now())));
        let (service, recorded) = fleet_recording(
            dataplanes,
            Granting::only(crate::platform::PlatformRight::ViewEstate),
        );

        service
            .set_dataplane_service(
                identity("a-reader"),
                DataPlaneId(Uuid::new_v4()),
                ServiceIntent::Disabled,
            )
            .await
            .expect_err("a reader disabled a cluster");

        assert!(recorded.entries().is_empty());
    }

    /// A cluster that failed provisioning cannot be returned to service, and
    /// the refusal happens after the row is loaded -- the one place a trail
    /// written before the save would have recorded a change that never
    /// reached the database.
    #[tokio::test]
    async fn a_transition_the_entity_refuses_records_nothing() {
        let (dataplanes, _) = holding(plane(DataPlaneStatus::Failed, None));
        let (service, recorded) = fleet_recording(
            dataplanes,
            Granting::only(crate::platform::PlatformRight::OperateFleet),
        );

        service
            .set_dataplane_service(
                identity("somebody"),
                DataPlaneId(Uuid::new_v4()),
                ServiceIntent::InService,
            )
            .await
            .expect_err("a failed cluster came back");

        assert!(recorded.entries().is_empty());
    }

    /// A cluster that has answered before comes back active; one that never
    /// has rejoins the path a freshly registered plane follows, where the
    /// heartbeat is what promotes it.
    #[tokio::test]
    async fn returning_to_service_puts_a_plane_back_on_the_path_it_was_on() {
        let (reported, _) = holding(plane(DataPlaneStatus::Draining, Some(Utc::now())));
        let back = fleet(
            reported,
            Granting::only(crate::platform::PlatformRight::OperateFleet),
        )
        .set_dataplane_service(
            identity("somebody"),
            DataPlaneId(Uuid::new_v4()),
            ServiceIntent::InService,
        )
        .await
        .expect("back");

        assert_eq!(back.status, DataPlaneStatus::Active);

        let (never, _) = holding(plane(DataPlaneStatus::Disabled, None));
        let back = fleet(
            never,
            Granting::only(crate::platform::PlatformRight::OperateFleet),
        )
        .set_dataplane_service(
            identity("somebody"),
            DataPlaneId(Uuid::new_v4()),
            ServiceIntent::InService,
        )
        .await
        .expect("back");

        assert_eq!(back.status, DataPlaneStatus::Provisioning);
    }

    /// Seeing the fleet is not permission to change what it accepts.
    #[tokio::test]
    async fn seeing_the_fleet_is_not_permission_to_take_a_plane_out_of_service() {
        let (dataplanes, written) = holding(plane(DataPlaneStatus::Active, Some(Utc::now())));

        let refused = fleet(
            dataplanes,
            Granting::only(crate::platform::PlatformRight::ViewEstate),
        )
        .set_dataplane_service(
            identity("somebody"),
            DataPlaneId(Uuid::new_v4()),
            ServiceIntent::Disabled,
        )
        .await
        .expect_err("a reader drained a cluster");

        let CoreError::MissingPlatformRight { right } = refused else {
            panic!("the refusal did not name a right: {refused}");
        };
        assert_eq!(right, "operate_fleet");
        assert!(written.lock().expect("the writes").is_empty());
    }

    /// Herald holds no platform right at all: it speaks for a cluster rather
    /// than for somebody. If this started needing one, every data plane would
    /// stop claiming its work at once.
    #[tokio::test]
    async fn herald_reads_its_own_deployments_without_a_platform_right() {
        let mut deployments = MockDeploymentRepository::new();
        deployments
            .expect_list_by_dataplane()
            .returning(|_| Box::pin(async { Ok(vec![]) }));

        let asking_about = DataPlaneId(uuid::Uuid::new_v4());
        let mut dataplanes = MockDataPlaneRepository::new();
        speaking_as(&mut dataplanes, asking_about);

        let listed = DataPlaneServiceImpl::new(
            dataplanes,
            deployments,
            Duration::seconds(90),
            Granting::nothing(),
            None::<NoIdentities>,
            Recording::new(),
        )
        .get_deployments_in_dataplane(
            identity("service-account-herald-service"),
            asking_about,
            ListDataPlaneDeploymentsCommand::new(None, None, None, None).unwrap(),
        )
        .await;

        assert!(listed.is_ok(), "{listed:?}");
    }

    /// Answers the resolution every Herald path now makes, with the data
    /// plane the test is about.
    fn speaking_as(dataplanes: &mut MockDataPlaneRepository, id: DataPlaneId) {
        dataplanes
            .expect_find_by_herald_subject()
            .returning(move |_| {
                let mut dataplane = DataPlane::new(
                    DataPlaneAllocation::Shared,
                    Region::new("somewhere"),
                    Capacity::new(1000, 1024, 10).expect("non-zero"),
                );
                dataplane.id = id;

                Box::pin(async move { Ok(Some(dataplane)) })
            });
    }

    fn service_with_deployments(
        deployments: Vec<Deployment>,
    ) -> DataPlaneServiceImpl<
        MockDataPlaneRepository,
        MockDeploymentRepository,
        Granting,
        NoIdentities,
        Recording,
    > {
        // Nobody: these tests read the estate as an operator, and the
        // resolution answering "not a Herald" is what sends them to the
        // platform right.
        let mut dataplane_repository = MockDataPlaneRepository::new();
        dataplane_repository
            .expect_find_by_herald_subject()
            .returning(|_| Box::pin(async { Ok(None) }));
        let mut deployment_repository = MockDeploymentRepository::new();
        deployment_repository
            .expect_list_by_dataplane()
            .return_once(move |_| {
                let deployments = deployments.clone();
                Box::pin(async move { Ok(deployments) })
            });

        DataPlaneServiceImpl::new(
            dataplane_repository,
            deployment_repository,
            Duration::seconds(90),
            Granting::everything(),
            None::<NoIdentities>,
            Recording::new(),
        )
    }

    fn operator() -> Identity {
        Identity::User(autharie_auth::User {
            scopes: Vec::new(),
            act: None,
            id: "operator".to_string(),
            username: "operator".to_string(),
            email: None,
            name: None,
            roles: vec!["autharie-operator".to_string()],
        })
    }

    fn customer() -> Identity {
        Identity::User(autharie_auth::User {
            scopes: Vec::new(),
            act: None,
            id: "customer".to_string(),
            username: "customer".to_string(),
            email: None,
            name: None,
            roles: vec![],
        })
    }

    fn heartbeat_service(
        allocation: DataPlaneAllocation,
        id: DataPlaneId,
        exists: bool,
    ) -> DataPlaneServiceImpl<
        MockDataPlaneRepository,
        MockDeploymentRepository,
        Granting,
        NoIdentities,
        Recording,
    > {
        let mut dataplanes = MockDataPlaneRepository::new();
        dataplanes
            .expect_find_by_herald_subject()
            .returning(move |_| {
                let mut dataplane = DataPlane::new(
                    allocation,
                    Region::new("somewhere"),
                    Capacity::new(1000, 1024, 10).expect("non-zero"),
                );
                dataplane.id = id;
                Box::pin(async move { Ok(Some(dataplane)) })
            });
        dataplanes
            .expect_touch_last_seen()
            .returning(move |_, _, _, _| Box::pin(async move { Ok(exists) }));

        fleet(dataplanes, Granting::nothing())
    }

    #[tokio::test]
    async fn a_heartbeat_answers_with_the_allocation_of_the_data_plane_it_recorded() {
        let id = DataPlaneId(Uuid::new_v4());
        let customer = DataPlaneAllocation::Customer {
            organisation_id: OrganisationId(Uuid::new_v4()),
            deployment_id: DeploymentId(Uuid::new_v4()),
            credential_id: crate::dataplane::credential::CloudCredentialId(Uuid::new_v4()),
        };

        let recorded = heartbeat_service(customer, id, true)
            .record_heartbeat(customer_herald(), id, None, None)
            .await
            .expect("a heartbeat for itself");

        assert_eq!(recorded, Some(customer));
    }

    #[tokio::test]
    async fn a_heartbeat_for_an_unknown_data_plane_answers_with_no_allocation() {
        let id = DataPlaneId(Uuid::new_v4());

        let recorded = heartbeat_service(DataPlaneAllocation::Shared, id, false)
            .record_heartbeat(customer_herald(), id, None, None)
            .await
            .expect("a heartbeat for itself");

        assert_eq!(recorded, None);
    }

    fn customer_herald() -> Identity {
        Identity::Client(autharie_auth::Client {
            id: "herald-subject".to_string(),
            client_id: "herald".to_string(),
            roles: vec![],
            scopes: vec![],
            act: None,
        })
    }

    /// Data planes are infrastructure. A customer knowing which cluster hosts
    /// them, how full it is, or that other clusters exist is a leak of the
    /// installation's shape, not a feature.
    #[tokio::test]
    async fn a_customer_cannot_see_the_data_plane_inventory() {
        let service = DataPlaneServiceImpl::new(
            MockDataPlaneRepository::new(),
            MockDeploymentRepository::new(),
            Duration::seconds(90),
            // What "customer" means now: granted nothing. It used to mean
            // "carries no realm role", which was a property of their token
            // rather than of anything somebody decided.
            Granting::nothing(),
            None::<NoIdentities>,
            Recording::new(),
        );

        let result = service.list_dataplanes(customer()).await;

        assert!(matches!(
            result,
            Err(CoreError::MissingPlatformRight { .. })
        ));
    }

    #[tokio::test]
    async fn an_operator_can() {
        let mut dataplane_repository = MockDataPlaneRepository::new();
        dataplane_repository
            .expect_list_all()
            .returning(|| Box::pin(async { Ok(Vec::new()) }));

        let service = DataPlaneServiceImpl::new(
            dataplane_repository,
            MockDeploymentRepository::new(),
            Duration::seconds(90),
            Granting::everything(),
            None::<NoIdentities>,
            Recording::new(),
        );

        assert!(service.list_dataplanes(operator()).await.is_ok());
    }

    /// Choosing where to run is a customer's decision, so the region list is
    /// open to everyone -- and says nothing about what is behind a region.
    #[tokio::test]
    async fn anyone_may_ask_which_regions_are_served() {
        let mut dataplane_repository = MockDataPlaneRepository::new();
        dataplane_repository.expect_list_all().returning(|| {
            Box::pin(async {
                Ok(vec![
                    dataplane_in("fr-par", DataPlaneStatus::Active),
                    dataplane_in("fr-par", DataPlaneStatus::Active),
                    dataplane_in("eu-west", DataPlaneStatus::Provisioning),
                    dataplane_in("dead", DataPlaneStatus::Failed),
                    dataplane_in("off", DataPlaneStatus::Disabled),
                ])
            })
        });

        let service = DataPlaneServiceImpl::new(
            dataplane_repository,
            MockDeploymentRepository::new(),
            Duration::seconds(90),
            Granting::everything(),
            None::<NoIdentities>,
            Recording::new(),
        );

        let regions = service.list_regions(customer()).await.expect("open to all");

        assert_eq!(
            regions.iter().map(Region::as_str).collect::<Vec<_>>(),
            ["eu-west", "fr-par"],
            "deduplicated, sorted, and without regions nothing can serve"
        );
    }

    fn dataplane_in(region: &str, status: DataPlaneStatus) -> DataPlane {
        DataPlane {
            blueprint: None,
            egress_address: None,
            shape: None,
            pending_shape: None,
            reshape_failure: None,
            provider: crate::dataplane::cloud_provider::Provider::Scaleway,
            herald: None,
            id: DataPlaneId(Uuid::new_v4()),
            allocation: DataPlaneAllocation::Shared,
            region: Region::new(region),
            status,
            capacity: Capacity::new(4_000, 8_192, 100).unwrap(),
            last_seen_at: None,
            created_at: Utc::now(),
            operator_version: None,
            gateway_address: None,
            failure_reason: None,
        }
    }

    fn identity(client_id: &str) -> Identity {
        Identity::Client(autharie_auth::Client {
            id: "id".to_string(),
            client_id: client_id.to_string(),
            roles: vec![],
            scopes: vec![],
            act: None,
        })
    }

    /// The same, speaking as a data plane the deployment is not on.
    fn outcome_service_speaking_elsewhere(
        deployment: Option<Deployment>,
    ) -> DataPlaneServiceImpl<
        MockDataPlaneRepository,
        MockDeploymentRepository,
        Granting,
        NoIdentities,
        Recording,
    > {
        let mut dataplanes = MockDataPlaneRepository::new();
        speaking_as(&mut dataplanes, DataPlaneId(Uuid::new_v4()));

        let mut deployment_repository = MockDeploymentRepository::new();
        deployment_repository
            .expect_get_for_update()
            .returning(move |_| {
                let deployment = deployment.clone();
                Box::pin(async move { Ok(deployment) })
            });
        deployment_repository.expect_update().never();

        DataPlaneServiceImpl::new(
            dataplanes,
            deployment_repository,
            Duration::seconds(90),
            Granting::everything(),
            None::<NoIdentities>,
            Recording::new(),
        )
    }

    fn outcome_service(
        deployment: Option<Deployment>,
        expect_update: usize,
    ) -> DataPlaneServiceImpl<
        MockDataPlaneRepository,
        MockDeploymentRepository,
        Granting,
        NoIdentities,
        Recording,
    > {
        // Speaking as the data plane the deployment is on, which is what a
        // correctly configured Herald is. The test that asserts the refusal
        // builds its own, speaking as somebody else.
        let speaking_as_id = deployment
            .as_ref()
            .map(|deployment| deployment.dataplane_id)
            .unwrap_or(DataPlaneId(Uuid::new_v4()));
        let mut dataplanes = MockDataPlaneRepository::new();
        speaking_as(&mut dataplanes, speaking_as_id);

        let mut deployment_repository = MockDeploymentRepository::new();
        deployment_repository
            .expect_get_for_update()
            .returning(move |_| {
                let deployment = deployment.clone();
                Box::pin(async move { Ok(deployment) })
            });
        deployment_repository
            .expect_update()
            .times(expect_update)
            .returning(|_| Box::pin(async { Ok(()) }));
        deployment_repository
            .expect_record_first_run()
            .returning(|_, _| Box::pin(async { Ok(()) }));

        DataPlaneServiceImpl::new(
            dataplanes,
            deployment_repository,
            Duration::seconds(90),
            Granting::everything(),
            None::<NoIdentities>,
            Recording::new(),
        )
    }

    fn removal_service(
        dataplanes: MockDataPlaneRepository,
        hosted: Vec<Deployment>,
    ) -> (
        DataPlaneServiceImpl<
            MockDataPlaneRepository,
            MockDeploymentRepository,
            Granting,
            NoIdentities,
            Recording,
        >,
        Recording,
    ) {
        let mut deployments = MockDeploymentRepository::new();
        deployments.expect_list_by_dataplane().returning(move |_| {
            let hosted = hosted.clone();
            Box::pin(async move { Ok(hosted) })
        });
        let recorded = Recording::new();
        let service = DataPlaneServiceImpl::new(
            dataplanes,
            deployments,
            Duration::seconds(90),
            Granting::only(crate::platform::PlatformRight::OperateFleet),
            None::<NoIdentities>,
            recorded.clone(),
        );

        (service, recorded)
    }

    fn removing(existing: DataPlane, outcome: Removal) -> MockDataPlaneRepository {
        let (mut dataplanes, _) = holding(existing);
        dataplanes
            .expect_remove()
            .returning(move |_| Box::pin(async move { Ok(outcome) }));
        dataplanes
    }

    #[tokio::test]
    async fn a_disabled_plane_hosting_nothing_is_removed_and_the_trail_says_so() {
        let existing = plane(DataPlaneStatus::Disabled, None);
        let id = existing.id;
        let (service, recorded) = removal_service(removing(existing, Removal::Removed), vec![]);

        service
            .delete_dataplane(identity("somebody"), id)
            .await
            .expect("removed");

        let entry = recorded.only();
        assert_eq!(entry.action, FleetAuditAction::DataPlaneRemoved);
        assert_eq!(entry.target, FleetTarget::DataPlane { id });
        let change = entry.change.expect("a status change");
        assert_eq!(change.before(), &json!({ "status": "disabled" }));
        assert_eq!(change.after(), &json!({ "status": "removed" }));
    }

    #[tokio::test]
    async fn a_failed_plane_can_be_removed_too() {
        let existing = plane(DataPlaneStatus::Failed, None);
        let id = existing.id;
        let (service, _) = removal_service(removing(existing, Removal::Removed), vec![]);

        service
            .delete_dataplane(identity("somebody"), id)
            .await
            .expect("removed");
    }

    #[tokio::test]
    async fn a_plane_that_is_still_in_service_is_refused_and_left_alone() {
        for status in [
            DataPlaneStatus::Active,
            DataPlaneStatus::Draining,
            DataPlaneStatus::Provisioning,
        ] {
            let existing = plane(status, None);
            let id = existing.id;
            let (dataplanes, _) = holding(existing);
            let (service, recorded) = removal_service(dataplanes, vec![]);

            let refused = service
                .delete_dataplane(identity("somebody"), id)
                .await
                .expect_err("an in-service plane was removed");

            assert!(
                matches!(refused, CoreError::DataPlaneCannotBeRemoved { .. }),
                "{refused}"
            );
            assert!(recorded.entries().is_empty());
        }
    }

    #[tokio::test]
    async fn a_plane_with_a_live_deployment_is_refused() {
        let existing = plane(DataPlaneStatus::Disabled, None);
        let id = existing.id;
        let (dataplanes, _) = holding(existing);
        let live = deleting_deployment(id);
        let (service, recorded) = removal_service(dataplanes, vec![live]);

        let refused = service
            .delete_dataplane(identity("somebody"), id)
            .await
            .expect_err("a plane hosting a deployment was removed");

        assert!(
            refused.to_string().contains("1 deployment(s) still live"),
            "{refused}"
        );
        assert!(recorded.entries().is_empty());
    }

    #[tokio::test]
    async fn a_plane_with_a_deployment_in_retention_is_refused() {
        let existing = plane(DataPlaneStatus::Disabled, None);
        let id = existing.id;
        let (dataplanes, _) = holding(existing);
        let mut gone = deployment_with_id(Uuid::new_v4(), Utc::now());
        gone.status = DeploymentStatus::Deleted;
        let (service, recorded) = removal_service(dataplanes, vec![gone]);

        let refused = service
            .delete_dataplane(identity("somebody"), id)
            .await
            .expect_err("a plane holding a restorable deployment was removed");

        assert!(
            refused.to_string().contains("can still be restored"),
            "{refused}"
        );
        assert!(recorded.entries().is_empty());
    }

    #[tokio::test]
    async fn a_plane_whose_infrastructure_is_not_released_is_refused_and_not_recorded() {
        let existing = plane(DataPlaneStatus::Disabled, None);
        let id = existing.id;
        let (service, recorded) =
            removal_service(removing(existing, Removal::InfrastructureRemains), vec![]);

        let refused = service
            .delete_dataplane(identity("somebody"), id)
            .await
            .expect_err("a plane with infrastructure was removed");

        assert!(
            refused.to_string().contains("not released yet"),
            "{refused}"
        );
        assert!(recorded.entries().is_empty());
    }

    #[tokio::test]
    async fn seeing_the_fleet_is_not_permission_to_remove_a_plane() {
        let (dataplanes, _) = holding(plane(DataPlaneStatus::Disabled, None));
        let service = DataPlaneServiceImpl::new(
            dataplanes,
            MockDeploymentRepository::new(),
            Duration::seconds(90),
            Granting::only(crate::platform::PlatformRight::ViewEstate),
            None::<NoIdentities>,
            Recording::new(),
        );

        let refused = service
            .delete_dataplane(identity("somebody"), DataPlaneId(Uuid::new_v4()))
            .await
            .expect_err("a reader removed a data plane");

        assert!(matches!(refused, CoreError::MissingPlatformRight { .. }));
    }

    fn deleting_deployment(dataplane_id: DataPlaneId) -> Deployment {
        let mut deployment = deployment_with_id(Uuid::new_v4(), Utc::now());
        deployment.dataplane_id = dataplane_id;
        deployment.status = crate::deployments::DeploymentStatus::Deleting;
        deployment
    }

    /// The gap this closes: a deleted deployment sat in `deleting` for ever,
    /// because nothing ever told the control plane the resources were gone.
    #[tokio::test]
    async fn a_deletion_reported_by_the_data_plane_is_recorded() {
        let dataplane_id = DataPlaneId(Uuid::new_v4());
        let deployment = deleting_deployment(dataplane_id);
        let command = ReportDeploymentOutcomeCommand {
            observed_version: None,
            dataplane_id,
            deployment_id: deployment.id,
            outcome: DeploymentOutcome::Deleted,
            reason: None,
            upgrade_run_id: None,
        };
        let service = outcome_service(Some(deployment), 1);

        let recorded = service
            .report_outcome(identity("service-account-herald-service"), command)
            .await
            .expect("herald may report");

        assert!(recorded);
    }

    /// Same rule as claim, ack and heartbeat. A caller able to forge an outcome
    /// could mark a live deployment deleted.
    #[tokio::test]
    async fn only_herald_may_report_an_outcome() {
        let dataplane_id = DataPlaneId(Uuid::new_v4());
        let deployment = deleting_deployment(dataplane_id);
        let command = ReportDeploymentOutcomeCommand {
            observed_version: None,
            dataplane_id,
            deployment_id: deployment.id,
            outcome: DeploymentOutcome::Deleted,
            reason: None,
            upgrade_run_id: None,
        };
        let service = outcome_service_speaking_elsewhere(Some(deployment));

        let result = service.report_outcome(identity("console"), command).await;

        assert!(matches!(result, Err(CoreError::PermissionDenied { .. })));
    }

    /// A data plane may only speak for what runs on it. Without this a
    /// misconfigured or compromised Herald could delete another data plane's
    /// deployments.
    #[tokio::test]
    async fn a_data_plane_cannot_report_about_another_data_planes_deployment() {
        let deployment = deleting_deployment(DataPlaneId(Uuid::new_v4()));
        let command = ReportDeploymentOutcomeCommand {
            observed_version: None,
            dataplane_id: DataPlaneId(Uuid::new_v4()),
            deployment_id: deployment.id,
            outcome: DeploymentOutcome::Deleted,
            reason: None,
            upgrade_run_id: None,
        };
        let service = outcome_service_speaking_elsewhere(Some(deployment));

        let result = service
            .report_outcome(identity("service-account-herald-service"), command)
            .await;

        assert!(matches!(result, Err(CoreError::PermissionDenied { .. })));
    }

    #[tokio::test]
    async fn a_rollback_report_is_checked_against_the_credential_and_changes_nothing_here() {
        let dataplane_id = DataPlaneId(Uuid::new_v4());
        let mut deployment = deleting_deployment(dataplane_id);
        deployment.status = crate::deployments::DeploymentStatus::Upgrading;
        let command = ReportDeploymentOutcomeCommand {
            observed_version: None,
            dataplane_id,
            deployment_id: deployment.id,
            outcome: DeploymentOutcome::RolledBack,
            reason: None,
            upgrade_run_id: None,
        };

        let refused = outcome_service_speaking_elsewhere(Some(deployment.clone()))
            .report_outcome(identity("console"), command.clone())
            .await;
        assert!(matches!(refused, Err(CoreError::PermissionDenied { .. })));

        let accepted = outcome_service(Some(deployment), 0)
            .report_outcome(identity("service-account-herald-service"), command)
            .await
            .expect("herald may report");
        assert!(!accepted);
    }

    fn running_report(deployment: &Deployment) -> ReportDeploymentOutcomeCommand {
        ReportDeploymentOutcomeCommand {
            observed_version: None,
            dataplane_id: deployment.dataplane_id,
            deployment_id: deployment.id,
            outcome: DeploymentOutcome::Running,
            reason: None,
            upgrade_run_id: None,
        }
    }

    fn recording_first_runs(
        deployment: &Deployment,
        recorded: Arc<Mutex<Vec<(DeploymentId, bool)>>>,
    ) -> DataPlaneServiceImpl<
        MockDataPlaneRepository,
        MockDeploymentRepository,
        Granting,
        NoIdentities,
        Recording,
    > {
        let mut dataplanes = MockDataPlaneRepository::new();
        speaking_as(&mut dataplanes, deployment.dataplane_id);
        let stored = deployment.clone();
        let mut deployments = MockDeploymentRepository::new();
        deployments.expect_get_for_update().returning(move |_| {
            let stored = stored.clone();
            Box::pin(async move { Ok(Some(stored)) })
        });
        deployments
            .expect_update()
            .returning(|_| Box::pin(async { Ok(()) }));
        deployments
            .expect_record_first_run()
            .returning(move |id, at| {
                recorded.lock().unwrap().push((*id, at.is_some()));
                Box::pin(async { Ok(()) })
            });
        DataPlaneServiceImpl::new(
            dataplanes,
            deployments,
            Duration::seconds(90),
            Granting::everything(),
            None::<NoIdentities>,
            Recording::new(),
        )
    }

    #[tokio::test]
    async fn a_running_report_that_moves_the_deployment_records_its_first_run() {
        let mut deployment = deleting_deployment(DataPlaneId(Uuid::new_v4()));
        deployment.status = crate::deployments::DeploymentStatus::InProgress;
        let recorded = Arc::new(Mutex::new(Vec::new()));

        let changed = recording_first_runs(&deployment, recorded.clone())
            .report_outcome(
                identity("service-account-herald-service"),
                running_report(&deployment),
            )
            .await
            .expect("herald may report");

        assert!(changed);
        assert_eq!(*recorded.lock().unwrap(), [(deployment.id, true)]);
    }

    #[tokio::test]
    async fn a_running_report_that_changes_nothing_records_a_run_without_a_date() {
        let mut deployment = deleting_deployment(DataPlaneId(Uuid::new_v4()));
        deployment.status = crate::deployments::DeploymentStatus::Successful;
        let recorded = Arc::new(Mutex::new(Vec::new()));

        let changed = recording_first_runs(&deployment, recorded.clone())
            .report_outcome(
                identity("service-account-herald-service"),
                running_report(&deployment),
            )
            .await
            .expect("herald may report");

        assert!(!changed);
        assert_eq!(*recorded.lock().unwrap(), [(deployment.id, false)]);
    }

    #[tokio::test]
    async fn a_running_report_about_a_deletion_records_no_run() {
        let deployment = deleting_deployment(DataPlaneId(Uuid::new_v4()));
        let recorded = Arc::new(Mutex::new(Vec::new()));

        recording_first_runs(&deployment, recorded.clone())
            .report_outcome(
                identity("service-account-herald-service"),
                running_report(&deployment),
            )
            .await
            .expect("herald may report");

        assert!(recorded.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_rollback_report_outside_an_upgrade_counts_as_the_instance_serving() {
        let dataplane_id = DataPlaneId(Uuid::new_v4());
        let mut deployment = deleting_deployment(dataplane_id);
        deployment.status = crate::deployments::DeploymentStatus::Failed;
        let command = ReportDeploymentOutcomeCommand {
            observed_version: None,
            dataplane_id,
            deployment_id: deployment.id,
            outcome: DeploymentOutcome::RolledBack,
            reason: None,
            upgrade_run_id: None,
        };

        let healed = outcome_service(Some(deployment), 1)
            .report_outcome(identity("service-account-herald-service"), command)
            .await
            .expect("herald may report");

        assert!(healed);
    }

    /// Reports are at-least-once and can outlive the row they describe.
    /// Answering with an error would have the data plane retry for ever.
    #[tokio::test]
    async fn a_report_for_an_unknown_deployment_is_not_an_error() {
        let command = ReportDeploymentOutcomeCommand {
            observed_version: None,
            dataplane_id: DataPlaneId(Uuid::new_v4()),
            deployment_id: crate::deployments::DeploymentId(Uuid::new_v4()),
            outcome: DeploymentOutcome::Deleted,
            reason: None,
            upgrade_run_id: None,
        };
        let service = outcome_service(None, 0);

        let recorded = service
            .report_outcome(identity("service-account-herald-service"), command)
            .await
            .expect("an unknown deployment is not a failure");

        assert!(!recorded);
    }

    #[tokio::test]
    async fn get_deployments_in_dataplane_applies_shard_partitioning() {
        let dataplane_id = DataPlaneId(Uuid::new_v4());
        let deployments: Vec<Deployment> = (0..8)
            .map(|i| {
                deployment_with_id(
                    Uuid::from_u128((i + 1) as u128),
                    Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, i as u32).unwrap(),
                )
            })
            .collect();
        let service = service_with_deployments(deployments);

        let shard_one = service
            .get_deployments_in_dataplane(
                operator(),
                dataplane_id,
                ListDataPlaneDeploymentsCommand::new(Some(1), Some(4), Some(50), None).unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(shard_one.len(), 2);
        assert!(
            shard_one
                .iter()
                .all(|deployment| (deployment.id.0.as_u128() % 4) == 1)
        );
    }

    #[tokio::test]
    async fn get_deployments_in_dataplane_applies_cursor_and_limit() {
        let dataplane_id = DataPlaneId(Uuid::new_v4());
        let mut deployments: Vec<Deployment> = (0..4)
            .map(|i| {
                deployment_with_id(
                    Uuid::from_u128((100 + i) as u128),
                    Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, (10 - i) as u32)
                        .unwrap(),
                )
            })
            .collect();
        deployments.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.0.cmp(&a.id.0))
        });
        let cursor = deployments[1].id.to_string();

        let service = service_with_deployments(deployments.clone());
        let page = service
            .get_deployments_in_dataplane(
                operator(),
                dataplane_id,
                ListDataPlaneDeploymentsCommand::new(Some(0), Some(1), Some(2), Some(cursor))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(page.len(), 2);
        assert_eq!(page[0].id, deployments[2].id);
        assert_eq!(page[1].id, deployments[3].id);
    }
}
