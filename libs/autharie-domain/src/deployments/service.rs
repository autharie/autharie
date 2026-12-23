use crate::{
    CoreError,
    backups::ArchivePrefix,
    dataplane::{
        cloud_provider::Provider,
        credential::CloudCredentialId,
        entities::DataPlane,
        location::admit_build,
        ports::DataPlaneRepository,
        value_objects::{
            Capacity, DataPlaneAllocation, DataPlaneId, DataPlaneMode, DataPlaneStatus,
            DeploymentResources, PlacementPolicy, PlacementRequest, PlacementWindows,
            PlatformBuilds, Region,
        },
    },
    deployments::{
        Deployment, DeploymentId, DeploymentStatus,
        commands::{CreateDeploymentCommand, Sizing, UpdateDeploymentCommand},
        distribution::Distribution,
        environment::namespace_for,
        network::NetworkAccess,
        ports::{DeploymentPolicy, DeploymentRepository, DeploymentService},
        provisioning::BuiltPlane,
    },
    offers::{Offer, open, ports::OfferOverrideRepository},
    organisation::{
        Organisation, OrganisationId, ports::OrganisationRepository, value_objects::Plan,
    },
    quotas::{
        ports::QuotaRepository,
        service::{live_deployments, require_deployments_room},
    },
    user::{UserId, ports::UserRepository},
};
use autharie_auth::Identity;
use chrono::{Duration, Utc};
use tracing::{error, info};

/// Refuses an operation that would land on top of one already rewriting the
/// instance. Stated once so the three call sites cannot drift.
fn refuse_if_busy(deployment: &Deployment, operation: &str) -> Result<(), CoreError> {
    if !deployment.is_busy() {
        return Ok(());
    }

    Err(CoreError::DeploymentBusy {
        deployment: deployment.id.0,
        status: deployment.status.to_string(),
        operation: operation.to_string(),
    })
}

fn refuse_closed_offer(
    offer: Offer,
    plan: Plan,
    organisation_override: Option<bool>,
) -> Result<(), CoreError> {
    if open(offer, plan, organisation_override) {
        return Ok(());
    }

    Err(CoreError::OfferNotOpenToPlan {
        offer: offer.to_string(),
        plan: plan.to_string(),
        opened_by: offer.cheapest_tier().to_string(),
    })
}

struct Placement {
    id: DeploymentId,
    dataplane_id: DataPlaneId,
    distribution: Distribution,
    resources: DeploymentResources,
}

fn draft(
    command: &CreateDeploymentCommand,
    organisation: &Organisation,
    creator: UserId,
    placement: Placement,
) -> Deployment {
    let now = Utc::now();
    Deployment {
        id: placement.id,
        organisation_id: command.organisation_id,
        dataplane_id: placement.dataplane_id,
        name: command.name.clone(),
        kind: command.kind.clone(),
        version: command.version.clone(),
        // Pending, always. A caller declaring its own deployment
        // successful was never a feature: the platform reports what
        // happened to it.
        status: DeploymentStatus::Pending,
        environment: command.environment,
        namespace: namespace_for(organisation.slug.as_str(), &command.name.0, placement.id),
        offer: Some(command.offer),
        restored_from: command.recovery.as_ref().map(|recovery| recovery.backup),
        resources: placement.resources,
        created_by: creator,
        created_at: now,
        updated_at: now,
        deployed_at: None,
        deleted_at: None,
        auto_upgrade: Default::default(),
        maintenance_window: None,
        // Reachable from anywhere until someone restricts it. A new
        // deployment nobody can reach is not a safe default, it is a
        // deployment that looks broken.
        network_access: NetworkAccess::Open,
        last_verified_restore_at: None,
        last_restore_drill_seconds: None,
        log_shipping_enabled: false,
        failure_reason: None,
        iam_settings: Default::default(),
        distribution: placement.distribution,
        topology: command.topology(),
    }
}

#[derive(Debug)]
pub struct DeploymentServiceImpl<D, U, DP, O, P, Q, F>
where
    D: DeploymentRepository,
    U: UserRepository,
    DP: DataPlaneRepository,
    O: OrganisationRepository,
    P: DeploymentPolicy,
    Q: QuotaRepository,
    F: OfferOverrideRepository,
{
    organisation_repository: O,
    deployment_repository: D,
    user_repository: U,
    dataplane_repository: DP,
    windows: PlacementWindows,
    policy: P,
    quotas: Q,
    offer_overrides: F,
    platform_builds: PlatformBuilds,
}

impl<D, U, DP, O, P, Q, F> DeploymentServiceImpl<D, U, DP, O, P, Q, F>
where
    D: DeploymentRepository,
    U: UserRepository,
    DP: DataPlaneRepository,
    O: OrganisationRepository,
    P: DeploymentPolicy,
    Q: QuotaRepository,
    F: OfferOverrideRepository,
{
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        deployment_repository: D,
        user_repository: U,
        dataplane_repository: DP,
        organisation_repository: O,
        windows: PlacementWindows,
        policy: P,
        quotas: Q,
        offer_overrides: F,
    ) -> Self {
        Self {
            deployment_repository,
            user_repository,
            dataplane_repository,
            organisation_repository,
            windows,
            policy,
            quotas,
            offer_overrides,
            platform_builds: PlatformBuilds::Unavailable,
        }
    }
}

impl<D, U, DP, O, P, Q, F> DeploymentServiceImpl<D, U, DP, O, P, Q, F>
where
    D: DeploymentRepository,
    U: UserRepository,
    DP: DataPlaneRepository,
    O: OrganisationRepository,
    P: DeploymentPolicy,
    Q: QuotaRepository,
    F: OfferOverrideRepository,
{
    pub fn with_platform_builds(mut self, platform_builds: PlatformBuilds) -> Self {
        self.platform_builds = platform_builds;
        self
    }

    async fn place_on_shared(
        &self,
        organisation_id: OrganisationId,
        pinned: Option<&Region>,
        provider: Option<Provider>,
        mode: DataPlaneMode,
        resources: DeploymentResources,
        offer: Offer,
    ) -> Result<DataPlane, CoreError> {
        let dataplane = self
            .dataplane_repository
            .find_available(PlacementRequest {
                region: pinned.cloned(),
                organisation_id,
                mode,
                resources,
                blueprint: offer.shared_blueprint(),
                provider,
                policy: PlacementPolicy::default(),
                seen_since: Utc::now() - self.windows.heartbeat_window,
            })
            .await?;

        match dataplane {
            Some(dataplane) => Ok(dataplane),
            None => {
                if let Some(region) = pinned
                    && !self.dataplane_repository.region_is_served(region).await?
                {
                    error!(region = %region.as_str(), "region is not served");
                    return Err(CoreError::UnknownRegion {
                        region: region.as_str().to_string(),
                    });
                }

                error!(%offer, "offer out of stock");
                Err(CoreError::OfferOutOfStock { offer })
            }
        }
    }

    /// Placement for `DataPlaneMode::Dedicated`. Never touches
    /// `find_available`: a dedicated data plane is looked up by owner, not
    /// chosen from a pool of candidates.
    ///
    /// Liveness is deliberately not required here, unlike shared placement's
    /// `accepts_placement`. A freshly provisioned cluster has never sent a
    /// heartbeat, so requiring `Reachable` would mean the first deployment on
    /// an organisation's own cluster could never be created. And unlike
    /// shared placement there is nowhere else to put it -- it is that
    /// organisation's cluster or nothing. The deployment is left in `Pending`
    /// until that data plane's Herald comes up and claims the action, which
    /// is the pull model working as designed, not a failure to handle.
    async fn place_on_dedicated(
        &self,
        organisation_id: OrganisationId,
        region: &Region,
        resources: DeploymentResources,
    ) -> Result<DataPlane, CoreError> {
        // Looked up first, and unconditionally: without this, two dedicated
        // deployments created before the first heartbeat would each
        // provision a cluster for the same organisation.
        let existing = self
            .dataplane_repository
            .find_dedicated_for_organisation(&organisation_id, region)
            .await?;

        if let Some(dataplane) = existing {
            // Liveness is skipped on this path, but status is not. Those are
            // different questions: liveness asks whether a cluster has
            // reported yet, and a freshly provisioned one never has. Status is
            // what an operator or a failed provision decided, and a plane that
            // is `Failed`, `Disabled` or `Draining` will not run what is put on
            // it -- accepting a deployment onto one would leave it `Pending`
            // for ever with nothing to explain why.
            //
            // Provisioning still accepts: that is the state every dedicated
            // plane passes through between being created and its Herald
            // reporting in, and refusing it would make the first deployment on
            // an organisation's own cluster impossible.
            // The trust `Provisioning` gets above has an upper bound. Past
            // it, a plane that has still never reported is not coming up, and
            // placing on it chooses an outcome nobody wants over an error.
            let stuck =
                dataplane.is_stuck_provisioning(Utc::now(), self.windows.provisioning_timeout);

            if stuck
                || !matches!(
                    dataplane.status,
                    DataPlaneStatus::Active | DataPlaneStatus::Provisioning
                )
            {
                error!(
                    region = %region.as_str(),
                    status = ?dataplane.status,
                    stuck,
                    "the organisation's dedicated data plane cannot accept placement"
                );

                return Err(CoreError::NoDataPlaneAvailable {
                    region: region.as_str().to_string(),
                    mode: "dedicated".to_string(),
                });
            }

            let placed = self
                .deployment_repository
                .list_by_dataplane(&dataplane.id)
                .await?;
            // Filtered here rather than in the query: `list_by_dataplane` also
            // serves Herald's enumeration of its own data plane, and narrowing
            // a Herald-facing endpoint to fix a placement sum is a change with
            // a much larger blast radius than the bug. What placement must not
            // do is reserve room for a deployment that no longer exists.
            let live: Vec<&Deployment> = placed
                .iter()
                .filter(|deployment| deployment.deleted_at.is_none())
                .collect();

            let used = live.iter().fold(
                DeploymentResources {
                    cpu_millis: 0,
                    memory_mib: 0,
                    storage_gib: 0,
                },
                |acc, deployment| DeploymentResources {
                    cpu_millis: acc
                        .cpu_millis
                        .saturating_add(deployment.resources.cpu_millis),
                    memory_mib: acc
                        .memory_mib
                        .saturating_add(deployment.resources.memory_mib),
                    storage_gib: acc
                        .storage_gib
                        .saturating_add(deployment.resources.storage_gib),
                },
            );

            if !dataplane.capacity.fits(used, resources) {
                error!(region = %region.as_str(), "dedicated data plane has no room");
                return Err(CoreError::NoDataPlaneAvailable {
                    region: region.as_str().to_string(),
                    mode: "dedicated".to_string(),
                });
            }

            // Checked second, and only once resources already fit: a plane
            // out of both room and count is reported for the resource
            // shortage, which is the bound raising the capacity numbers
            // alone would not fix anyway.
            if !dataplane.capacity.admits(live.len() as u32) {
                error!(region = %region.as_str(), "dedicated data plane is at its deployment limit");
                return Err(CoreError::DataPlaneAtDeploymentLimit {
                    region: region.as_str().to_string(),
                    mode: "dedicated".to_string(),
                });
            }

            return Ok(dataplane);
        }

        Err(CoreError::ProvisioningUnavailable {
            reason: format!(
                "This installation cannot create clusters, so it cannot serve a dedicated \
                 deployment in '{}'. Either create it in shared mode, or register a data \
                 plane for this organisation and install the autharie-dataplane chart into \
                 its cluster -- the next dedicated deployment will be placed on it.",
                region.as_str()
            ),
        })
    }

    fn minimum_capacity(resources: DeploymentResources) -> Result<Capacity, CoreError> {
        Capacity::new(
            resources.cpu_millis.max(1),
            resources.memory_mib.max(1),
            resources.storage_gib.max(1),
        )
    }

    /// Placement for `Distribution::CustomerCloud`: a data plane of its own,
    /// registered in `Provisioning` for this one deployment.
    ///
    /// Nothing is looked up first: the plane belongs to a deployment that does
    /// not exist yet, so there is never one to reuse. The cluster itself is not
    /// created here -- that takes minutes and is claimed by a provisioner, so
    /// the request only records the intent. The deployment waits in `Pending`
    /// like one on a dedicated plane that has not reported yet.
    async fn place_on_customer_cloud(
        &self,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        region: &Region,
        resources: DeploymentResources,
        credential_id: CloudCredentialId,
    ) -> Result<DataPlane, CoreError> {
        let dataplane = DataPlane::new(
            DataPlaneAllocation::Customer {
                organisation_id,
                deployment_id,
                credential_id,
            },
            region.clone(),
            Self::minimum_capacity(resources)?,
        );

        self.dataplane_repository.save(&dataplane).await?;

        Ok(dataplane)
    }

    async fn place_on_exclusive(
        &self,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        region: &Region,
        resources: DeploymentResources,
        offer: Offer,
        chosen: Option<Provider>,
    ) -> Result<DataPlane, CoreError> {
        let Some(blueprint) = offer.blueprint() else {
            return Err(CoreError::InternalError(format!(
                "the {offer} offer has no cluster to build"
            )));
        };
        let PlatformBuilds::Available(shapes) = &self.platform_builds else {
            return Err(CoreError::ProvisioningUnavailable {
                reason: "platform clusters are not configured on this installation".to_string(),
            });
        };
        let provider = chosen.unwrap_or(Provider::Scaleway);
        let location = self
            .dataplane_repository
            .location_use(provider, region)
            .await?;
        admit_build(location.as_ref(), region, blueprint, offer)?;
        let shape = shapes.default_for(blueprint).clone();
        shapes.limits.admit_in_fleet(
            self.dataplane_repository.nodes_in_use().await?,
            shape.max_nodes,
        )?;

        let mut dataplane = DataPlane::to_build(
            DataPlaneAllocation::Exclusive {
                organisation_id,
                deployment_id,
            },
            region.clone(),
            Self::minimum_capacity(resources)?,
            blueprint,
            shape,
        );

        dataplane.provider = provider;

        self.dataplane_repository.save(&dataplane).await?;

        Ok(dataplane)
    }

    async fn abandon_unrecorded(&self, dataplane: &mut DataPlane) {
        dataplane.fail("the deployment this cluster was for could not be recorded");
        if let Err(error) = self.dataplane_repository.save(dataplane).await {
            error!(
                dataplane = %dataplane.id,
                %error,
                "could not mark a built data plane failed after its deployment was refused"
            );
        }
    }

    /// Places a deployment, with no question about who asked.
    ///
    /// The only callers are `create_deployment`, which asks first, and the
    /// recovery path, whose authorisation happened where the archive was
    /// read. Asking again there would ask a different question: an operator
    /// restoring somebody's deployment is not a member of their organisation
    /// and never will be.
    pub async fn place(&self, command: CreateDeploymentCommand) -> Result<Deployment, CoreError> {
        let user = self
            .user_repository
            .find_by_sub(&command.created_by.to_string())
            .await?
            .ok_or(CoreError::InvalidIdentity)?;

        self.place_as(user.id, command).await
    }

    async fn organisation_of(
        &self,
        command: &CreateDeploymentCommand,
    ) -> Result<Organisation, CoreError> {
        self.organisation_repository
            .find_by_id(&command.organisation_id)
            .await?
            .ok_or(CoreError::OrganisationNotFound {
                id: command.organisation_id.0,
            })
    }

    pub async fn place_as(
        &self,
        creator: UserId,
        command: CreateDeploymentCommand,
    ) -> Result<Deployment, CoreError> {
        // Read before anything is placed. An offer the organisation's tier does
        // not open must be refused before a cluster is chosen for it, and
        // certainly before one is provisioned.
        let organisation = self.organisation_of(&command).await?;

        if command.sizing() == Sizing::Offer
            && command.recovery.is_none()
            && !command.offer_from_tier()
        {
            let overrides = self.offer_overrides.overrides(organisation.id).await?;
            refuse_closed_offer(
                command.offer,
                organisation.plan,
                overrides.get(&command.offer).copied(),
            )?;
        }

        // Every deployment is a database and a pod somewhere, so what an
        // organisation may hold is counted across all of them, whatever the
        // offer. Counted under the organisation's advisory lock: two requests
        // racing would each see the same count and both be placed.
        //
        // A recovery brings back a deployment that already counted.
        if command.recovery.is_none() {
            self.organisation_repository
                .lock_instance_count(&organisation.id)
                .await?;
            let live = live_deployments(&self.deployment_repository, organisation.id).await?;
            require_deployments_room(
                &self.quotas,
                organisation.id,
                organisation.plan,
                command.editor_limits(),
                live,
            )
            .await?;
        }

        // Both read from the offer, so what reserves room on a data plane and
        // what the customer bought cannot disagree.
        //
        // Except for a recovery, whose size comes from the deployment it is
        // bringing back: an offer revised since then could size it smaller
        // than the archive it has to hold.
        let mode = command.offer.mode();
        let resources = match (command.recovery.as_ref(), command.sizing()) {
            (Some(recovery), _) => recovery.resources,
            (None, Sizing::Platform(resources)) => resources,
            (None, Sizing::Offer) => command.offer.resources(),
        };

        let id = DeploymentId(uuid::Uuid::new_v4());

        let mut dataplane = match (command.distribution(), mode, command.offer.blueprint()) {
            (Distribution::CustomerCloud { credential_id, .. }, _, _) => {
                self.place_on_customer_cloud(
                    command.organisation_id,
                    id,
                    &command.region,
                    resources,
                    *credential_id,
                )
                .await?
            }
            (Distribution::Shared, _, Some(_)) => {
                self.place_on_exclusive(
                    command.organisation_id,
                    id,
                    &command.region,
                    resources,
                    command.offer,
                    command
                        .pinned_region()
                        .then(|| command.provider())
                        .flatten(),
                )
                .await?
            }
            (_, DataPlaneMode::Shared, _) => {
                self.place_on_shared(
                    command.organisation_id,
                    command.pinned_region().then_some(&command.region),
                    command.provider(),
                    mode,
                    resources,
                    command.offer,
                )
                .await?
            }
            (_, DataPlaneMode::Dedicated, _) => {
                self.place_on_dedicated(command.organisation_id, &command.region, resources)
                    .await?
            }
        };

        let deployment = draft(
            &command,
            &organisation,
            creator,
            Placement {
                id,
                dataplane_id: dataplane.id,
                distribution: command.distribution().clone(),
                resources,
            },
        );

        info!(
            "try create new deployment {:?} kind: {}",
            deployment.name, deployment.kind
        );

        let inserted = self
            .deployment_repository
            .insert(deployment.clone())
            .await
            .map_err(|e| {
                error!("failed to create deployment: {}", e);
                e
            });

        if let Err(error) = inserted {
            if matches!(
                dataplane.allocation,
                DataPlaneAllocation::Customer { .. } | DataPlaneAllocation::Exclusive { .. }
            ) {
                self.abandon_unrecorded(&mut dataplane).await;
            }
            return Err(error);
        }

        Ok(deployment)
    }
}

/// A deployment belonging to another organisation answers exactly like one
/// that does not exist -- distinguishing the two would confirm its existence to
/// someone who has no business asking.
fn owned_by(
    deployment: Option<Deployment>,
    organisation_id: OrganisationId,
    deployment_id: DeploymentId,
) -> Result<Deployment, CoreError> {
    deployment
        .filter(|deployment| deployment.organisation_id == organisation_id)
        .ok_or(CoreError::DeploymentNotFound {
            id: deployment_id.0,
        })
}

impl<D, U, DP, O, P, Q, F> DeploymentService for DeploymentServiceImpl<D, U, DP, O, P, Q, F>
where
    D: DeploymentRepository,
    U: UserRepository,
    DP: DataPlaneRepository,
    O: OrganisationRepository,
    P: DeploymentPolicy,
    Q: QuotaRepository,
    F: OfferOverrideRepository,
{
    async fn create_deployment(
        &self,
        identity: Identity,
        command: CreateDeploymentCommand,
    ) -> Result<Deployment, CoreError> {
        self.policy
            .can_create_deployments(identity, command.organisation_id)
            .await?;

        self.place(command).await
    }

    async fn get_deployment(
        &self,
        deployment_id: DeploymentId,
    ) -> Result<Option<Deployment>, CoreError> {
        self.deployment_repository.get_by_id(deployment_id).await
    }

    async fn get_deployment_for_organisation(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<Deployment, CoreError> {
        // Before the read, so somebody who may not look here cannot learn
        // which ids exist from the difference between a refusal and a
        // not-found.
        self.policy
            .can_view_deployments(identity, organisation_id)
            .await?;

        let deployment = self.deployment_repository.get_by_id(deployment_id).await?;

        owned_by(deployment, organisation_id, deployment_id)
    }

    async fn get_provisioning_for_organisation(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<Option<BuiltPlane>, CoreError> {
        let deployment = self
            .get_deployment_for_organisation(identity, organisation_id, deployment_id)
            .await?;

        Ok(self
            .dataplane_repository
            .find_by_id(&deployment.dataplane_id)
            .await?
            .as_ref()
            .and_then(|plane| BuiltPlane::of(plane, &deployment.status)))
    }

    async fn list_deployments_by_organisation(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<Vec<Deployment>, CoreError> {
        self.policy
            .can_view_deployments(identity, organisation_id)
            .await?;

        self.deployment_repository
            .list_by_organisation(organisation_id)
            .await
    }

    async fn update_deployment(
        &self,
        deployment_id: DeploymentId,
        command: UpdateDeploymentCommand,
    ) -> Result<Deployment, CoreError> {
        if command.is_empty() {
            return Err(CoreError::InternalError(
                "Update command cannot be empty".to_string(),
            ));
        }

        let mut deployment = self
            .deployment_repository
            .get_for_update(deployment_id)
            .await?
            .ok_or(CoreError::DeploymentNotFound {
                id: deployment_id.0,
            })?;

        refuse_if_busy(&deployment, "changed")?;

        if let Some(name) = command.name {
            deployment.name = name;
        }
        if let Some(log_shipping_enabled) = command.log_shipping_enabled {
            deployment.log_shipping_enabled = log_shipping_enabled;
        }

        deployment.updated_at = chrono::Utc::now();

        self.deployment_repository
            .update(deployment.clone())
            .await?;
        Ok(deployment)
    }

    async fn update_deployment_for_organisation(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        command: UpdateDeploymentCommand,
    ) -> Result<Deployment, CoreError> {
        self.policy
            .can_manage_deployments(identity.clone(), organisation_id)
            .await?;

        let deployment = self
            .get_deployment_for_organisation(identity, organisation_id, deployment_id)
            .await?;

        self.update_deployment(deployment.id, command).await
    }

    async fn purgeable_deployments(
        &self,
        retention: Duration,
    ) -> Result<Vec<ArchivePrefix>, CoreError> {
        self.deployment_repository
            .list_purgeable(Utc::now() - retention)
            .await
    }

    async fn purge_deployment(
        &self,
        id: &DeploymentId,
        retention: Duration,
    ) -> Result<bool, CoreError> {
        self.deployment_repository
            .purge(id, Utc::now() - retention)
            .await
    }

    async fn list_all_live_deployments(&self) -> Result<Vec<Deployment>, CoreError> {
        self.deployment_repository.list_all_live().await
    }

    async fn delete_deployment(
        &self,
        deployment_id: DeploymentId,
    ) -> Result<Deployment, CoreError> {
        // Read before deleting, not after: the row is soft-deleted, so reading
        // it back would work -- but it would come back already marked, and the
        // action payload would describe a deployment in the state that follows
        // the deletion rather than the one being deleted.
        let deployment = self
            .deployment_repository
            .get_for_update(deployment_id)
            .await?
            .ok_or(CoreError::DeploymentNotFound {
                id: deployment_id.0,
            })?;

        refuse_if_busy(&deployment, "deleted")?;

        self.deployment_repository.delete(deployment_id).await?;

        Ok(deployment)
    }

    async fn delete_deployment_for_organisation(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<Deployment, CoreError> {
        self.policy
            .can_delete_deployments(identity.clone(), organisation_id)
            .await?;

        self.policy
            .can_view_deployments(identity, organisation_id)
            .await?;
        let deployment = self
            .deployment_repository
            .get_for_update(deployment_id)
            .await?;
        let deployment = owned_by(deployment, organisation_id, deployment_id)?;

        refuse_if_busy(&deployment, "deleted")?;

        self.deployment_repository.delete(deployment.id).await?;

        Ok(deployment)
    }
}

#[cfg(test)]
mod tests {
    /// This suite is about placement and state transitions, not about who may
    /// ask. The rule has its own tests below, with a double that refuses.
    struct Allowed;

    impl super::DeploymentPolicy for Allowed {
        async fn can_view_deployments(
            &self,
            _: autharie_auth::Identity,
            _: super::OrganisationId,
        ) -> Result<(), super::CoreError> {
            Ok(())
        }
        async fn can_create_deployments(
            &self,
            _: autharie_auth::Identity,
            _: super::OrganisationId,
        ) -> Result<(), super::CoreError> {
            Ok(())
        }
        async fn can_manage_deployments(
            &self,
            _: autharie_auth::Identity,
            _: super::OrganisationId,
        ) -> Result<(), super::CoreError> {
            Ok(())
        }
        async fn can_delete_deployments(
            &self,
            _: autharie_auth::Identity,
            _: super::OrganisationId,
        ) -> Result<(), super::CoreError> {
            Ok(())
        }
    }

    struct Refused;

    impl super::DeploymentPolicy for Refused {
        async fn can_view_deployments(
            &self,
            _: autharie_auth::Identity,
            _: super::OrganisationId,
        ) -> Result<(), super::CoreError> {
            Err(super::CoreError::PermissionDenied {
                reason: "no".to_string(),
            })
        }
        async fn can_create_deployments(
            &self,
            _: autharie_auth::Identity,
            _: super::OrganisationId,
        ) -> Result<(), super::CoreError> {
            Err(super::CoreError::PermissionDenied {
                reason: "no".to_string(),
            })
        }
        async fn can_manage_deployments(
            &self,
            _: autharie_auth::Identity,
            _: super::OrganisationId,
        ) -> Result<(), super::CoreError> {
            Err(super::CoreError::PermissionDenied {
                reason: "no".to_string(),
            })
        }
        async fn can_delete_deployments(
            &self,
            _: autharie_auth::Identity,
            _: super::OrganisationId,
        ) -> Result<(), super::CoreError> {
            Err(super::CoreError::PermissionDenied {
                reason: "no".to_string(),
            })
        }
    }

    fn caller() -> autharie_auth::Identity {
        autharie_auth::Identity::User(autharie_auth::User {
            scopes: Vec::new(),
            act: None,
            id: uuid::Uuid::from_u128(9).to_string(),
            username: "somebody".to_string(),
            email: None,
            name: None,
            roles: Vec::new(),
        })
    }

    use super::*;
    use crate::dataplane::value_objects::DeploymentResources;
    use crate::{
        dataplane::{
            entities::DataPlane,
            ports::MockDataPlaneRepository,
            value_objects::{
                Capacity, DataPlaneAllocation, DataPlaneId, DataPlaneMode, DataPlaneStatus, Region,
            },
        },
        deployments::ports::MockDeploymentRepository,
        deployments::{DeploymentKind, DeploymentName, DeploymentStatus},
        user::UserId,
    };
    use chrono::Utc;
    use uuid::Uuid;

    use crate::{offers::service::fixtures::InMemoryOffers, quotas::fixtures::InMemoryQuotas};

    fn no_live_deployments() -> MockDeploymentRepository {
        let mut deployments = MockDeploymentRepository::new();
        deployments
            .expect_list_by_organisation()
            .returning(|_| Box::pin(async { Ok(Vec::new()) }));

        deployments
    }

    fn an_organisation(
        plan: crate::organisation::value_objects::Plan,
    ) -> crate::organisation::Organisation {
        use crate::organisation::value_objects::{
            OrganisationLimits, OrganisationName, OrganisationSlug, OrganisationStatus,
        };

        let now = Utc::now();

        crate::organisation::Organisation {
            id: OrganisationId(Uuid::nil()),
            name: OrganisationName::new("acme").unwrap(),
            slug: OrganisationSlug::new("acme").unwrap(),
            owner_id: crate::user::UserId(Uuid::nil()),
            status: OrganisationStatus::Active,
            plan,
            limits: OrganisationLimits::from_plan(&plan),
            created_at: now,
            updated_at: now,
            deleted_at: None,
            mcp_enabled: false,
        }
    }

    /// An organisation on the tier that opens everything.
    ///
    /// Most of these tests are about placement, not about who may buy what.
    /// The tier gate has tests of its own, where the plan is the subject
    /// rather than a prerequisite.
    fn organisations_on(
        plan: crate::organisation::value_objects::Plan,
    ) -> crate::organisation::ports::MockOrganisationRepository {
        let mut organisations = crate::organisation::ports::MockOrganisationRepository::new();
        organisations
            .expect_find_by_id()
            .returning(move |_| Box::pin(std::future::ready(Ok(Some(an_organisation(plan))))));
        organisations
            .expect_lock_instance_count()
            .returning(|_| Box::pin(std::future::ready(Ok(()))));

        organisations
    }

    struct StubUserRepository;

    impl crate::user::ports::UserRepository for StubUserRepository {
        fn upsert_by_email(
            &self,
            user: &crate::user::User,
        ) -> impl std::future::Future<Output = Result<crate::user::User, CoreError>> + Send
        {
            let cloned = crate::user::User {
                id: user.id,
                email: user.email.clone(),
                name: user.name.clone(),
                sub: user.sub.clone(),
                created_at: user.created_at,
                updated_at: user.updated_at,
            };
            async move { Ok(cloned) }
        }

        fn find_by_sub(
            &self,
            sub: &str,
        ) -> impl std::future::Future<Output = Result<Option<crate::user::User>, CoreError>> + Send
        {
            let sub = sub.to_string();
            async move {
                let Ok(parsed) = Uuid::parse_str(&sub) else {
                    return Ok(None);
                };
                Ok(Some(crate::user::User {
                    id: UserId(parsed),
                    email: "user@example.com".to_string(),
                    name: "User".to_string(),
                    sub,
                    created_at: Utc::now(),
                    updated_at: Utc::now(),
                }))
            }
        }

        async fn find_by_email(
            &self,
            _email: &str,
        ) -> Result<Option<crate::user::User>, CoreError> {
            unreachable!("this suite does not look anybody up by address")
        }
    }

    fn sample_deployment(
        deployment_id: DeploymentId,
        organisation_id: OrganisationId,
    ) -> Deployment {
        Deployment {
            topology: Default::default(),
            id: deployment_id,
            organisation_id,
            dataplane_id: DataPlaneId(Uuid::new_v4()),
            name: DeploymentName("tenant".to_string()),
            kind: DeploymentKind::Keycloak,
            version: crate::version::Version::new(1, 0, 0),
            status: DeploymentStatus::Pending,
            namespace: "default".to_string(),
            environment: crate::deployments::environment::Environment::Development,
            offer: None,
            restored_from: None,
            resources: DeploymentResources::DEFAULT,
            created_by: UserId(Uuid::new_v4()),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            deployed_at: None,
            deleted_at: None,
            auto_upgrade: Default::default(),
            maintenance_window: None,
            network_access: NetworkAccess::Open,
            last_verified_restore_at: None,
            last_restore_drill_seconds: None,
            log_shipping_enabled: false,
            failure_reason: None,
            iam_settings: Default::default(),
            distribution: Default::default(),
        }
    }

    fn sample_dataplane() -> DataPlane {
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
            region: Region::new("local"),
            status: DataPlaneStatus::Active,
            capacity: Capacity::new(5000, 10240, 10).unwrap(),
            last_seen_at: Some(Utc::now()),
            created_at: Utc::now(),
            operator_version: None,
            gateway_address: None,
            failure_reason: None,
        }
    }

    fn windows() -> PlacementWindows {
        PlacementWindows::new(Duration::seconds(90), Duration::minutes(30))
    }

    /// A dedicated data plane that has never reported -- the state a freshly
    /// provisioned cluster is in, and the one `place_on_dedicated` must still
    /// place on.
    fn dedicated_dataplane(organisation_id: OrganisationId, capacity: Capacity) -> DataPlane {
        DataPlane {
            blueprint: None,
            egress_address: None,
            shape: None,
            pending_shape: None,
            reshape_failure: None,
            provider: crate::dataplane::cloud_provider::Provider::Scaleway,
            herald: None,
            id: DataPlaneId(Uuid::new_v4()),
            allocation: DataPlaneAllocation::Dedicated { organisation_id },
            region: Region::new("eu-west"),
            status: DataPlaneStatus::Provisioning,
            capacity,
            last_seen_at: None,
            created_at: Utc::now(),
            operator_version: None,
            gateway_address: None,
            failure_reason: None,
        }
    }

    #[tokio::test]
    async fn create_deployment_persists() {
        let mut mock_repo = no_live_deployments();
        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        mock_repo
            .expect_insert()
            .times(1)
            .withf(|deployment| deployment.name.0 == "tenant")
            .returning(|_| Box::pin(async { Ok(()) }));
        mock_dataplane_repo
            .expect_find_available()
            .times(1)
            .returning(|_| {
                let dataplane = sample_dataplane();
                Box::pin(async move { Ok(Some(dataplane)) })
            });

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );
        let command = CreateDeploymentCommand::new(
            OrganisationId(Uuid::new_v4()),
            DeploymentName("tenant".to_string()),
            DeploymentKind::Keycloak,
            crate::version::Version::new(1, 0, 0),
            UserId(Uuid::new_v4()),
            crate::deployments::environment::Environment::Development,
            Region::new("fr-par"),
            crate::offers::Offer::Standard,
        )
        .expect("a creatable name");

        let result = service.create_deployment(caller(), command).await;
        assert!(result.is_ok());
    }

    async fn created_with(command: CreateDeploymentCommand) -> Deployment {
        created_on(
            crate::organisation::value_objects::Plan::Enterprise,
            command,
        )
        .await
    }

    async fn created_on(
        plan: crate::organisation::value_objects::Plan,
        command: CreateDeploymentCommand,
    ) -> Deployment {
        let mut mock_repo = no_live_deployments();
        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        mock_repo
            .expect_insert()
            .times(1)
            .returning(|_| Box::pin(async { Ok(()) }));
        mock_dataplane_repo
            .expect_find_available()
            .times(1)
            .returning(|_| {
                let dataplane = sample_dataplane();
                Box::pin(async move { Ok(Some(dataplane)) })
            });

        DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(plan),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        )
        .create_deployment(caller(), command)
        .await
        .expect("created")
    }

    fn a_create_command() -> CreateDeploymentCommand {
        CreateDeploymentCommand::new(
            OrganisationId(Uuid::new_v4()),
            DeploymentName("tenant".to_string()),
            DeploymentKind::Keycloak,
            crate::version::Version::new(1, 0, 0),
            UserId(Uuid::new_v4()),
            crate::deployments::environment::Environment::Development,
            Region::new("fr-par"),
            crate::offers::Offer::Standard,
        )
        .expect("a creatable name")
    }

    fn a_catalogue_tier(offer: Offer) -> crate::billing::Tier {
        crate::billing::Tier {
            code: crate::billing::TierCode::parse("pro-2026").expect("a tier code"),
            name: "Pro".to_string(),
            monthly_price: crate::billing::Money::from_minor(4900),
            offer,
            features: std::collections::BTreeSet::new(),
            engines: vec![DeploymentKind::Ferriskey, DeploymentKind::Keycloak],
            hostings: vec![crate::billing::Hosting::Shared],
            availability: crate::billing::OfferVisibility::Available,
            description: None,
            unit: crate::billing::BillingUnit::PerDeploymentMonth,
            entered_price: crate::billing::Money::from_minor(4900),
            vat_rate_bp: 0,
            limits: crate::billing::TierLimits::default(),
            legacy: false,
            catalogue: None,
        }
    }

    #[tokio::test]
    async fn a_command_subscribed_to_a_catalogue_tier_is_placed_even_when_its_offer_is_closed_to_the_plan()
     {
        use crate::organisation::value_objects::Plan;

        assert!(!Offer::Scale.is_open_to(Plan::Free));
        let command = a_create_command()
            .subscribed_to(&a_catalogue_tier(Offer::Scale))
            .expect("a managed offer suits keycloak");

        let created = created_on(Plan::Free, command).await;

        assert_eq!(created.offer, Some(Offer::Scale));
        assert_eq!(created.resources, Offer::Scale.resources());
    }

    #[tokio::test]
    async fn a_legacy_command_with_an_offer_closed_to_the_plan_is_still_refused() {
        use crate::organisation::value_objects::Plan;

        let mut dataplanes = MockDataPlaneRepository::new();
        dataplanes.expect_find_available().never();
        let mut deployments = MockDeploymentRepository::new();
        deployments.expect_insert().never();

        let refused = DeploymentServiceImpl::new(
            deployments,
            StubUserRepository,
            dataplanes,
            organisations_on(Plan::Free),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        )
        .create_deployment(caller(), a_create_command())
        .await
        .expect_err("the standard offer is not open to the free tier");

        assert!(
            matches!(refused, CoreError::OfferNotOpenToPlan { .. }),
            "{refused}"
        );
    }

    #[tokio::test]
    async fn a_command_requesting_a_tier_still_has_its_offer_checked_until_the_tier_is_chosen() {
        use crate::organisation::value_objects::Plan;

        let command = a_create_command().requesting_tier(Some(
            crate::billing::TierCode::parse("pro-2026").expect("a tier code"),
        ));

        let refused = DeploymentServiceImpl::new(
            no_live_deployments(),
            StubUserRepository,
            MockDataPlaneRepository::new(),
            organisations_on(Plan::Free),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        )
        .create_deployment(caller(), command)
        .await
        .expect_err("a request alone does not subscribe");

        assert!(
            matches!(refused, CoreError::OfferNotOpenToPlan { .. }),
            "{refused}"
        );
    }

    #[tokio::test]
    async fn a_deployment_created_without_a_topology_is_single() {
        let created = created_with(a_create_command()).await;

        assert_eq!(
            created.topology,
            crate::deployments::topology::Topology::SINGLE
        );
    }

    #[tokio::test]
    async fn a_deployment_sized_by_the_platform_takes_its_resources_whatever_the_plan() {
        use crate::{
            dataplane::value_objects::DeploymentResources, organisation::value_objects::Plan,
        };

        let resources = DeploymentResources::new(1000, 2048, 10).expect("resources");
        let created = created_on(Plan::Free, a_create_command().sized_by_platform(resources)).await;

        assert_eq!(created.resources, resources);
        assert_eq!(created.offer, Some(crate::offers::Offer::Standard));
    }

    #[tokio::test]
    async fn a_deployment_created_with_a_topology_keeps_it() {
        use crate::deployments::topology::Topology;

        let created =
            created_with(a_create_command().with_topology(Topology::HIGH_AVAILABILITY)).await;

        assert_eq!(created.topology, Topology::HIGH_AVAILABILITY);
    }

    /// #136: a mistyped id and someone else's deployment must be
    /// indistinguishable to the caller. Both are `DeploymentNotFound`, not the
    /// opaque `InternalError` that used to turn either one into a 500.
    #[tokio::test]
    async fn a_deployment_that_does_not_exist_is_not_found_rather_than_broken() {
        let mut mock_repo = no_live_deployments();
        let mock_dataplane_repo = MockDataPlaneRepository::new();
        let deployment_id = DeploymentId(Uuid::new_v4());
        let organisation_id = OrganisationId(Uuid::new_v4());

        mock_repo
            .expect_get_by_id()
            .times(1)
            .returning(|_| Box::pin(async { Ok(None) }));

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );
        let result = service
            .get_deployment_for_organisation(caller(), organisation_id, deployment_id)
            .await;

        match result {
            Err(CoreError::DeploymentNotFound { id }) => assert_eq!(id, deployment_id.0),
            other => panic!("expected DeploymentNotFound, got {other:?}"),
        }
    }

    /// The other branch of the same guarantee: a deployment that exists, but
    /// under a different organisation, must answer exactly like one that does
    /// not exist at all -- nothing here may hint that it is out there
    /// somewhere else.
    #[tokio::test]
    async fn a_deployment_belonging_to_another_organisation_is_not_found_rather_than_broken() {
        let mut mock_repo = no_live_deployments();
        let mock_dataplane_repo = MockDataPlaneRepository::new();
        let deployment_id = DeploymentId(Uuid::new_v4());
        let organisation_id = OrganisationId(Uuid::new_v4());
        let other_org = OrganisationId(Uuid::new_v4());

        let deployment = sample_deployment(deployment_id, other_org);
        mock_repo.expect_get_by_id().times(1).returning(move |_| {
            let deployment = deployment.clone();
            Box::pin(async move { Ok(Some(deployment)) })
        });

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );
        let result = service
            .get_deployment_for_organisation(caller(), organisation_id, deployment_id)
            .await;

        match result {
            Err(CoreError::DeploymentNotFound { id }) => assert_eq!(id, deployment_id.0),
            other => panic!("expected DeploymentNotFound, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn update_deployment_rejects_empty_command() {
        let service = DeploymentServiceImpl::new(
            no_live_deployments(),
            StubUserRepository,
            MockDataPlaneRepository::new(),
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );
        let result = service
            .update_deployment(DeploymentId(Uuid::new_v4()), UpdateDeploymentCommand::new())
            .await;

        assert!(matches!(result, Err(CoreError::InternalError(_))));
    }

    #[tokio::test]
    async fn update_deployment_renames_and_leaves_the_platform_record_alone() {
        let mut mock_repo = no_live_deployments();
        let mock_dataplane_repo = MockDataPlaneRepository::new();
        let deployment_id = DeploymentId(Uuid::new_v4());
        let organisation_id = OrganisationId(Uuid::new_v4());
        let deployment = sample_deployment(deployment_id, organisation_id);
        let before = deployment.clone();

        mock_repo
            .expect_get_for_update()
            .times(1)
            .returning(move |_| {
                let deployment = deployment.clone();
                Box::pin(async move { Ok(Some(deployment)) })
            });

        mock_repo
            .expect_update()
            .times(1)
            .withf(|deployment| deployment.name.0 == "renamed")
            .returning(|_| Box::pin(async { Ok(()) }));

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );
        let command = UpdateDeploymentCommand::new()
            .with_name(DeploymentName("renamed".to_string()))
            .expect("a publishable name");

        let after = service
            .update_deployment(deployment_id, command)
            .await
            .expect("renamed");

        assert_eq!(after.name.0, "renamed");
        assert_eq!(
            (
                after.kind,
                &after.version,
                after.status,
                &after.namespace,
                after.deployed_at
            ),
            (
                before.kind,
                &before.version,
                before.status,
                &before.namespace,
                before.deployed_at
            )
        );
    }

    #[tokio::test]
    async fn update_deployment_can_turn_on_log_shipping() {
        let mut mock_repo = no_live_deployments();
        let mock_dataplane_repo = MockDataPlaneRepository::new();
        let deployment_id = DeploymentId(Uuid::new_v4());
        let organisation_id = OrganisationId(Uuid::new_v4());
        let deployment = sample_deployment(deployment_id, organisation_id);
        assert!(!deployment.log_shipping_enabled);

        mock_repo
            .expect_get_for_update()
            .times(1)
            .returning(move |_| {
                let deployment = deployment.clone();
                Box::pin(async move { Ok(Some(deployment)) })
            });

        mock_repo
            .expect_update()
            .times(1)
            .withf(|deployment| deployment.log_shipping_enabled)
            .returning(|_| Box::pin(async { Ok(()) }));

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );
        let command = UpdateDeploymentCommand::new().with_log_shipping_enabled(true);

        let result = service.update_deployment(deployment_id, command).await;
        assert!(result.unwrap().log_shipping_enabled);
    }

    #[tokio::test]
    async fn list_deployments_delegates() {
        let mut mock_repo = MockDeploymentRepository::new();
        let mock_dataplane_repo = MockDataPlaneRepository::new();
        let organisation_id = OrganisationId(Uuid::new_v4());
        let deployments = vec![sample_deployment(
            DeploymentId(Uuid::new_v4()),
            organisation_id,
        )];

        mock_repo
            .expect_list_by_organisation()
            .times(1)
            .returning(move |_| {
                let deployments = deployments.clone();
                Box::pin(async move { Ok(deployments) })
            });

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );
        let result = service
            .list_deployments_by_organisation(caller(), organisation_id)
            .await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap().len(), 1);
    }

    /// The mode is no longer something a caller asks for, so a test that
    /// wants one names the offer that carries it.
    /// The gate the whole offer model exists for. A free organisation reaching
    /// for a cluster of its own is refused before anything is placed -- and
    /// certainly before anything is provisioned, which costs money.
    #[tokio::test]
    async fn a_tier_that_does_not_open_an_offer_refuses_it() {
        use crate::organisation::value_objects::Plan;

        let mut deployments = MockDeploymentRepository::new();
        deployments.expect_insert().never();

        let mut dataplanes = MockDataPlaneRepository::new();
        dataplanes.expect_find_available().never();

        let service = DeploymentServiceImpl::new(
            deployments,
            StubUserRepository,
            dataplanes,
            organisations_on(Plan::Free),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );

        let refused = service
            .create_deployment(caller(), command_for("fr-par", DataPlaneMode::Dedicated))
            .await
            .expect_err("a free organisation was sold a cluster of its own");

        let CoreError::OfferNotOpenToPlan {
            plan, opened_by, ..
        } = refused
        else {
            panic!("got {refused}");
        };

        assert_eq!(plan, "free");
        // The refusal names what would change the answer, rather than leaving
        // the customer to guess between four tiers.
        assert_eq!(opened_by, "enterprise");
    }

    /// And the same offer goes through for a tier that does open it, so the
    /// test above is about the gate rather than about dedicated placement
    /// being broken.
    #[tokio::test]
    async fn a_tier_that_opens_it_gets_through_the_gate() {
        use crate::organisation::value_objects::Plan;

        let mut dataplanes = MockDataPlaneRepository::new();
        dataplanes
            .expect_find_dedicated_for_organisation()
            .returning(|_, _| Box::pin(async { Ok(None) }));

        let service = DeploymentServiceImpl::new(
            no_live_deployments(),
            StubUserRepository,
            dataplanes,
            organisations_on(Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );

        let refused = service
            .create_deployment(caller(), command_for("fr-par", DataPlaneMode::Dedicated))
            .await
            .expect_err("this installation provisions nothing");

        // It got past the tier and failed on the missing plane, which is the
        // placement refusing honestly rather than the gate refusing early.
        assert!(
            matches!(refused, CoreError::ProvisioningUnavailable { .. }),
            "got {refused}"
        );
    }

    fn command_for(region: &str, mode: DataPlaneMode) -> CreateDeploymentCommand {
        let offer = match mode {
            DataPlaneMode::Shared => crate::offers::Offer::Standard,
            DataPlaneMode::Dedicated => crate::offers::Offer::Private,
        };

        CreateDeploymentCommand::new(
            OrganisationId(Uuid::new_v4()),
            DeploymentName("tenant".to_string()),
            DeploymentKind::Keycloak,
            crate::version::Version::new(1, 0, 0),
            UserId(Uuid::new_v4()),
            crate::deployments::environment::Environment::Development,
            Region::new(region),
            offer,
        )
        .expect("a creatable name")
    }

    fn serving(times: usize, found: Option<DataPlane>) -> MockDataPlaneRepository {
        let mut planes = MockDataPlaneRepository::new();
        planes
            .expect_find_available()
            .times(times)
            .returning(move |_| {
                let found = found.clone();
                Box::pin(async move { Ok(found) })
            });
        planes
    }

    fn service_over(
        planes: MockDataPlaneRepository,
    ) -> DeploymentServiceImpl<
        MockDeploymentRepository,
        StubUserRepository,
        MockDataPlaneRepository,
        impl crate::organisation::ports::OrganisationRepository,
        Allowed,
        InMemoryQuotas,
        InMemoryOffers,
    > {
        let mut deployments = no_live_deployments();
        deployments
            .expect_insert()
            .returning(|_| Box::pin(async { Ok(()) }));

        DeploymentServiceImpl::new(
            deployments,
            StubUserRepository,
            planes,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        )
    }

    /// @spec-oplace-3
    /// @spec-oplace-16
    #[tokio::test]
    async fn the_region_of_the_command_does_not_reach_shared_placement() {
        let mut planes = MockDataPlaneRepository::new();
        planes
            .expect_find_available()
            .times(1)
            .withf(|request| {
                request.region.is_none()
                    && request.mode == DataPlaneMode::Shared
                    && request.blueprint.is_none()
            })
            .returning(|_| {
                let dataplane = sample_dataplane();
                Box::pin(async move { Ok(Some(dataplane)) })
            });

        let result = service_over(planes)
            .create_deployment(caller(), command_for("fr-par", DataPlaneMode::Shared))
            .await;

        assert!(result.is_ok());
    }

    /// @spec-oplace-5
    #[tokio::test]
    async fn a_launch_deployment_asks_for_a_launch_plane() {
        let mut planes = MockDataPlaneRepository::new();
        planes
            .expect_find_available()
            .times(1)
            .withf(|request| {
                request.blueprint == Some(crate::dataplane::blueprint::ClusterBlueprint::Launch)
            })
            .returning(|_| {
                let dataplane = sample_dataplane();
                Box::pin(async move { Ok(Some(dataplane)) })
            });
        let command = command_for("fr-par", DataPlaneMode::Shared)
            .subscribed_to(&a_catalogue_tier(crate::offers::Offer::Launch))
            .unwrap();

        let service = service_over(planes);
        let result = service.create_deployment(caller(), command).await;

        assert!(result.is_ok(), "{result:?}");
    }

    /// @spec-oplace-13
    #[tokio::test]
    async fn a_chosen_provider_and_region_reach_shared_placement() {
        let mut planes = MockDataPlaneRepository::new();
        planes
            .expect_find_available()
            .times(1)
            .withf(|request| {
                request.region.as_ref().map(|r| r.as_str()) == Some("nl-ams")
                    && request.provider == Some(Provider::Scaleway)
            })
            .returning(|_| {
                let dataplane = sample_dataplane();
                Box::pin(async move { Ok(Some(dataplane)) })
            });

        let result = service_over(planes)
            .create_deployment(
                caller(),
                command_for("nl-ams", DataPlaneMode::Shared)
                    .pin_region()
                    .with_provider(Provider::Scaleway),
            )
            .await;

        assert!(result.is_ok());
    }

    /// @spec-oplace-10
    #[tokio::test]
    async fn a_pinned_region_reaches_shared_placement() {
        let mut planes = MockDataPlaneRepository::new();
        planes
            .expect_find_available()
            .times(1)
            .withf(|request| request.region.as_ref().map(|r| r.as_str()) == Some("eu-west"))
            .returning(|_| {
                let dataplane = sample_dataplane();
                Box::pin(async move { Ok(Some(dataplane)) })
            });

        let result = service_over(planes)
            .create_deployment(
                caller(),
                command_for("eu-west", DataPlaneMode::Shared).pin_region(),
            )
            .await;

        assert!(result.is_ok());
    }

    /// @spec-oplace-4
    /// @spec-oplace-6
    /// @spec-oplace-7
    #[tokio::test]
    async fn no_plane_for_the_offer_is_out_of_stock_whatever_the_reason() {
        let mut planes = serving(1, None);
        planes.expect_region_is_served().never();
        planes.expect_region_blocked_by_deployment_count().never();

        let result = service_over(planes)
            .create_deployment(caller(), command_for("fr-par", DataPlaneMode::Shared))
            .await;

        assert!(
            matches!(
                result,
                Err(CoreError::OfferOutOfStock {
                    offer: crate::offers::Offer::Standard
                })
            ),
            "{result:?}"
        );
    }

    /// @spec-oplace-10
    #[tokio::test]
    async fn a_pinned_region_nobody_serves_is_unknown() {
        let mut planes = serving(1, None);
        planes
            .expect_region_is_served()
            .times(1)
            .withf(|region| region.as_str() == "antarctica")
            .returning(|_| Box::pin(async { Ok(false) }));

        let result = service_over(planes)
            .create_deployment(
                caller(),
                command_for("antarctica", DataPlaneMode::Shared).pin_region(),
            )
            .await;

        match result {
            Err(CoreError::UnknownRegion { region }) => assert_eq!(region, "antarctica"),
            other => panic!("expected UnknownRegion, got {other:?}"),
        }
    }

    /// @spec-oplace-10
    /// @spec-oplace-14
    #[tokio::test]
    async fn a_pinned_region_that_is_served_without_room_is_out_of_stock() {
        let mut planes = serving(1, None);
        planes
            .expect_region_is_served()
            .times(1)
            .returning(|_| Box::pin(async { Ok(true) }));

        let result = service_over(planes)
            .create_deployment(
                caller(),
                command_for("fr-par", DataPlaneMode::Shared).pin_region(),
            )
            .await;

        assert!(
            matches!(result, Err(CoreError::OfferOutOfStock { .. })),
            "{result:?}"
        );
    }

    /// The distinction costs nothing when placement succeeds: the extra query
    /// is only asked once there is a failure to explain.
    #[tokio::test]
    async fn a_successful_placement_never_asks_whether_the_region_is_served() {
        let mut mock_repo = no_live_deployments();
        mock_repo
            .expect_insert()
            .returning(|_| Box::pin(async { Ok(()) }));

        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        mock_dataplane_repo.expect_find_available().returning(|_| {
            let dataplane = sample_dataplane();
            Box::pin(async move { Ok(Some(dataplane)) })
        });
        mock_dataplane_repo.expect_region_is_served().never();

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );

        assert!(
            service
                .create_deployment(caller(), command_for("fr-par", DataPlaneMode::Shared))
                .await
                .is_ok()
        );
    }

    /// The provisioner is the one exception to the pull model, and it must
    /// stay that way: a shared deployment always has a pool to draw from, so
    /// nothing on this path may ever reach for it.
    #[tokio::test]
    async fn a_free_organisation_can_restore_the_sandbox_it_already_holds() {
        let mut mock_repo = no_live_deployments();
        mock_repo
            .expect_insert()
            .times(1)
            .returning(|_| Box::pin(async { Ok(()) }));
        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        mock_dataplane_repo.expect_find_available().returning(|_| {
            let dataplane = sample_dataplane();
            Box::pin(async move { Ok(Some(dataplane)) })
        });
        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Free),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );
        let mut command = command_for("fr-par", DataPlaneMode::Shared);
        command.offer = crate::offers::Offer::Sandbox;
        let restoring = command.recovering(crate::deployments::commands::Recovery {
            backup: crate::backups::BackupId(Uuid::new_v4()),
            resources: crate::offers::Offer::Sandbox.resources(),
            topology: Default::default(),
        });

        service
            .place(restoring)
            .await
            .expect("a restore brings back what was already bought");
    }

    #[tokio::test]
    async fn a_shared_deployment_never_calls_the_provisioner() {
        let mut mock_repo = no_live_deployments();
        mock_repo
            .expect_insert()
            .returning(|_| Box::pin(async { Ok(()) }));

        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        mock_dataplane_repo.expect_find_available().returning(|_| {
            let dataplane = sample_dataplane();
            Box::pin(async move { Ok(Some(dataplane)) })
        });

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );

        let result = service
            .create_deployment(caller(), command_for("fr-par", DataPlaneMode::Shared))
            .await;

        assert!(result.is_ok());
    }

    fn customer_cloud_command() -> CreateDeploymentCommand {
        let mut command = command_for("fr-par", DataPlaneMode::Shared);
        command.kind = DeploymentKind::Ferriskey;
        command
            .with_distribution(crate::deployments::distribution::tests::customer_cloud())
            .expect("ferriskey may use the customer cloud")
    }

    #[tokio::test]
    async fn a_customer_cloud_deployment_saves_a_provisioning_plane_and_never_calls_the_provisioner()
     {
        let mut mock_repo = no_live_deployments();
        mock_repo
            .expect_insert()
            .times(1)
            .withf(|deployment| {
                matches!(deployment.distribution, Distribution::CustomerCloud { .. })
                    && deployment.status == DeploymentStatus::Pending
            })
            .returning(|_| Box::pin(async { Ok(()) }));

        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        mock_dataplane_repo.expect_find_available().times(0);
        mock_dataplane_repo
            .expect_find_dedicated_for_organisation()
            .times(0);
        mock_dataplane_repo
            .expect_save()
            .times(1)
            .withf(|dataplane| {
                dataplane.status == DataPlaneStatus::Provisioning
                    && dataplane.herald.is_none()
                    && matches!(dataplane.allocation, DataPlaneAllocation::Customer { .. })
            })
            .returning(|_| Box::pin(async { Ok(()) }));

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );

        let deployment = service
            .create_deployment(caller(), customer_cloud_command())
            .await
            .expect("placed");

        assert!(matches!(
            deployment.distribution,
            Distribution::CustomerCloud { .. }
        ));
    }

    #[tokio::test]
    async fn a_plane_whose_deployment_could_not_be_recorded_is_marked_failed_with_a_reason() {
        let mut mock_repo = no_live_deployments();
        mock_repo.expect_insert().times(1).returning(|_| {
            Box::pin(async {
                Err(CoreError::DatabaseError {
                    message: "down".to_string(),
                })
            })
        });

        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        let mut saves = mockall::Sequence::new();
        mock_dataplane_repo
            .expect_save()
            .times(1)
            .in_sequence(&mut saves)
            .withf(|dataplane| dataplane.status == DataPlaneStatus::Provisioning)
            .returning(|_| Box::pin(async { Ok(()) }));
        mock_dataplane_repo
            .expect_save()
            .times(1)
            .in_sequence(&mut saves)
            .withf(|dataplane| {
                dataplane.status == DataPlaneStatus::Failed
                    && dataplane
                        .failure_reason
                        .as_deref()
                        .is_some_and(|reason| !reason.is_empty())
            })
            .returning(|_| Box::pin(async { Ok(()) }));

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );

        let result = service
            .create_deployment(caller(), customer_cloud_command())
            .await;

        assert!(matches!(result, Err(CoreError::DatabaseError { .. })));
    }

    fn starter_command() -> CreateDeploymentCommand {
        offer_command(Offer::Starter)
    }

    fn offer_command(offer: Offer) -> CreateDeploymentCommand {
        use crate::billing::{Hosting, Money, OfferVisibility, Tier, TierCode};

        let tier = Tier {
            code: TierCode::parse(&format!("{offer}-2026")).expect("a tier code"),
            name: offer.to_string(),
            monthly_price: Money::from_minor(4900),
            entered_price: Money::from_minor(4900),
            vat_rate_bp: 0,
            offer,
            features: std::collections::BTreeSet::new(),
            engines: vec![DeploymentKind::Ferriskey, DeploymentKind::Keycloak],
            hostings: vec![Hosting::Shared],
            availability: OfferVisibility::Available,
            description: None,
            unit: crate::billing::BillingUnit::PerDeploymentMonth,
            limits: crate::billing::TierLimits::default(),
            legacy: false,
            catalogue: None,
        };

        command_for("fr-par", DataPlaneMode::Shared)
            .subscribed_to(&tier)
            .expect("the tier suits keycloak")
    }

    fn starter_service(
        deployments: MockDeploymentRepository,
        planes: MockDataPlaneRepository,
    ) -> impl DeploymentService {
        DeploymentServiceImpl::new(
            deployments,
            StubUserRepository,
            planes,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        )
        .with_platform_builds(PlatformBuilds::Available(starter_shapes()))
    }

    fn starter_shapes() -> crate::dataplane::shape::PlatformShapes {
        use crate::dataplane::shape::{ClusterShape, PlatformShapes, ShapeLimits};

        PlatformShapes::new(
            ShapeLimits {
                node_types: vec!["DEV1-M".to_string()],
                min_nodes: 1,
                max_nodes: 3,
                max_volume_gib: 100,
                fleet_max_nodes: 6,
            },
            ClusterShape::new("DEV1-M", 1, 3, 100).expect("a shape"),
            ClusterShape::new("DEV1-M", 2, 2, 40).expect("a shape"),
            ClusterShape::new("DEV1-M", 1, 1, 20).expect("a shape"),
        )
        .expect("defaults within the limits")
    }

    fn with_nodes_in_use(planes: &mut MockDataPlaneRepository, in_use: u32) {
        planes
            .expect_nodes_in_use()
            .returning(move || Box::pin(async move { Ok(in_use) }));
        with_location(planes, true, None, 0);
    }

    fn with_location(
        planes: &mut MockDataPlaneRepository,
        open: bool,
        max_clusters: Option<u32>,
        clusters_in_use: u32,
    ) {
        planes
            .expect_location_use()
            .returning(move |provider, region| {
                let found = crate::dataplane::location::LocationUse {
                    location: crate::dataplane::location::PlatformLocation {
                        provider,
                        region: region.clone(),
                        open,
                        max_clusters,
                    },
                    clusters_in_use,
                };
                Box::pin(async move { Ok(Some(found)) })
            });
    }

    /// @spec-offers-17
    #[tokio::test]
    async fn a_starter_deployment_saves_an_exclusive_plane_in_provisioning_and_looks_up_no_plane() {
        let command = starter_command();
        let organisation_id = command.organisation_id;

        let mut mock_repo = no_live_deployments();
        mock_repo
            .expect_insert()
            .times(1)
            .returning(|_| Box::pin(async { Ok(()) }));

        let saved = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        with_nodes_in_use(&mut mock_dataplane_repo, 0);
        mock_dataplane_repo.expect_find_available().times(0);
        mock_dataplane_repo
            .expect_find_dedicated_for_organisation()
            .times(0);
        let sink = std::sync::Arc::clone(&saved);
        mock_dataplane_repo
            .expect_save()
            .times(1)
            .returning(move |plane| {
                sink.lock().expect("lock").push(plane.clone());
                Box::pin(async { Ok(()) })
            });

        let deployment = starter_service(mock_repo, mock_dataplane_repo)
            .create_deployment(caller(), command)
            .await
            .expect("placed");

        let saved = saved.lock().expect("lock");
        let [plane] = saved.as_slice() else {
            panic!("one plane, got {}", saved.len());
        };
        assert_eq!(
            plane.allocation,
            DataPlaneAllocation::Exclusive {
                organisation_id,
                deployment_id: deployment.id,
            }
        );
        assert_eq!(
            plane.blueprint,
            Some(crate::dataplane::blueprint::ClusterBlueprint::Starter)
        );
        assert_eq!(plane.status, DataPlaneStatus::Provisioning);
        assert_eq!(plane.shape, Some(starter_shapes().starter));
        assert_eq!(deployment.dataplane_id, plane.id);
        assert_eq!(deployment.status, DeploymentStatus::Pending);
    }

    fn starter_in(region: &str) -> CreateDeploymentCommand {
        let mut command = starter_command()
            .pin_region()
            .with_provider(Provider::Scaleway);
        command.region = Region::new(region);
        command
    }

    fn regional_starter_service(
        deployments: MockDeploymentRepository,
        planes: MockDataPlaneRepository,
    ) -> impl DeploymentService {
        DeploymentServiceImpl::new(
            deployments,
            StubUserRepository,
            planes,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        )
        .with_platform_builds(PlatformBuilds::Available(starter_shapes()))
    }

    /// @spec-oplace-19
    #[tokio::test]
    async fn a_starter_deployment_is_built_in_the_region_it_asked_for() {
        let mut mock_repo = no_live_deployments();
        mock_repo
            .expect_insert()
            .times(1)
            .returning(|_| Box::pin(async { Ok(()) }));
        let saved = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut planes = MockDataPlaneRepository::new();
        with_nodes_in_use(&mut planes, 0);
        let sink = std::sync::Arc::clone(&saved);
        planes.expect_save().times(1).returning(move |plane| {
            sink.lock().expect("lock").push(plane.clone());
            Box::pin(async { Ok(()) })
        });

        regional_starter_service(mock_repo, planes)
            .create_deployment(caller(), starter_in("pl-waw"))
            .await
            .expect("placed");

        let saved = saved.lock().expect("lock");
        let [plane] = saved.as_slice() else {
            panic!("one plane, got {}", saved.len());
        };
        assert_eq!(plane.region.as_str(), "pl-waw");
        assert_eq!(plane.provider, Provider::Scaleway);
    }

    fn on_ovh(offer: Offer) -> CreateDeploymentCommand {
        let mut command = offer_command(offer)
            .pin_region()
            .with_provider(Provider::Ovh);
        command.region = Region::new("GRA11");
        command
    }

    async fn placed_on_ovh(offer: Offer) -> crate::dataplane::entities::DataPlane {
        let mut mock_repo = no_live_deployments();
        mock_repo
            .expect_insert()
            .times(1)
            .returning(|_| Box::pin(async { Ok(()) }));
        let saved = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut planes = MockDataPlaneRepository::new();
        with_nodes_in_use(&mut planes, 0);
        let sink = std::sync::Arc::clone(&saved);
        planes.expect_save().times(1).returning(move |plane| {
            sink.lock().expect("lock").push(plane.clone());
            Box::pin(async { Ok(()) })
        });

        regional_starter_service(mock_repo, planes)
            .create_deployment(caller(), on_ovh(offer))
            .await
            .expect("placed");

        let saved = saved.lock().expect("lock");
        let [plane] = saved.as_slice() else {
            panic!("one plane, got {}", saved.len());
        };
        plane.clone()
    }

    /// @spec-ovhdev-2
    #[tokio::test]
    async fn a_dev_deployment_on_ovhcloud_is_placed_on_an_exclusive_ovh_plane() {
        let plane = placed_on_ovh(Offer::Dev).await;

        assert_eq!(plane.provider, Provider::Ovh);
        assert_eq!(plane.region.as_str(), "GRA11");
        assert_eq!(
            plane.blueprint,
            Some(crate::dataplane::blueprint::ClusterBlueprint::Dev)
        );
        assert!(matches!(
            plane.allocation,
            DataPlaneAllocation::Exclusive { .. }
        ));
    }

    /// @spec-ovhstarter-2
    #[tokio::test]
    async fn a_starter_deployment_on_ovhcloud_is_placed_on_an_exclusive_ovh_plane() {
        let plane = placed_on_ovh(Offer::Starter).await;

        assert_eq!(plane.provider, Provider::Ovh);
        assert_eq!(plane.region.as_str(), "GRA11");
        assert_eq!(
            plane.blueprint,
            Some(crate::dataplane::blueprint::ClusterBlueprint::Starter)
        );
        assert!(matches!(
            plane.allocation,
            DataPlaneAllocation::Exclusive { .. }
        ));
    }

    /// @spec-oplace-19
    #[tokio::test]
    async fn a_starter_deployment_in_a_region_the_platform_does_not_build_in_is_refused() {
        let mut mock_repo = no_live_deployments();
        mock_repo.expect_insert().never();
        let mut planes = MockDataPlaneRepository::new();
        planes
            .expect_location_use()
            .returning(|_, _| Box::pin(async { Ok(None) }));
        planes.expect_save().never();

        let refused = regional_starter_service(mock_repo, planes)
            .create_deployment(caller(), starter_in("us-east-1"))
            .await
            .expect_err("nothing is built there");

        assert!(
            matches!(refused, CoreError::RegionNotBuildable { ref region } if region == "us-east-1"),
            "{refused}"
        );
    }

    /// @spec-capacity-2
    #[tokio::test]
    async fn a_starter_deployment_in_a_closed_location_is_refused_and_writes_nothing() {
        let mut mock_repo = no_live_deployments();
        mock_repo.expect_insert().never();
        let mut planes = MockDataPlaneRepository::new();
        with_location(&mut planes, false, None, 0);
        planes.expect_nodes_in_use().never();
        planes.expect_save().never();

        let refused = regional_starter_service(mock_repo, planes)
            .create_deployment(caller(), starter_in("pl-waw"))
            .await
            .expect_err("the location is closed");

        assert!(
            matches!(refused, CoreError::RegionNotBuildable { ref region } if region == "pl-waw"),
            "{refused}"
        );
    }

    /// @spec-capacity-1
    #[tokio::test]
    async fn a_starter_deployment_in_a_full_location_is_out_of_stock_before_the_fleet_cap() {
        let mut mock_repo = no_live_deployments();
        mock_repo.expect_insert().never();
        let mut planes = MockDataPlaneRepository::new();
        with_location(&mut planes, true, Some(2), 2);
        planes.expect_nodes_in_use().never();
        planes.expect_save().never();

        let refused = regional_starter_service(mock_repo, planes)
            .create_deployment(caller(), starter_in("nl-ams"))
            .await
            .expect_err("the location is full");

        assert!(
            matches!(
                refused,
                CoreError::OfferOutOfStock {
                    offer: crate::offers::Offer::Starter
                }
            ),
            "{refused}"
        );
    }

    /// @spec-capacity-3
    #[tokio::test]
    async fn a_location_without_a_cap_leaves_the_refusal_to_the_fleet_cap() {
        let mut mock_repo = no_live_deployments();
        mock_repo.expect_insert().never();
        let mut planes = MockDataPlaneRepository::new();
        with_location(&mut planes, true, None, 1_000);
        planes
            .expect_nodes_in_use()
            .returning(|| Box::pin(async { Ok(5) }));
        planes.expect_save().never();

        let refused = regional_starter_service(mock_repo, planes)
            .create_deployment(caller(), starter_in("nl-ams"))
            .await
            .expect_err("only the fleet cap refuses");

        assert!(
            matches!(
                refused,
                CoreError::Shape(crate::dataplane::shape::ShapeError::FleetCapReached { .. })
            ),
            "{refused}"
        );
    }

    /// @spec-shape-5
    #[tokio::test]
    async fn a_starter_deployment_past_the_fleet_cap_is_refused_and_writes_nothing() {
        let mut mock_repo = no_live_deployments();
        mock_repo.expect_insert().never();
        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        with_nodes_in_use(&mut mock_dataplane_repo, 5);
        mock_dataplane_repo.expect_save().never();

        let refused = starter_service(mock_repo, mock_dataplane_repo)
            .create_deployment(caller(), starter_command())
            .await
            .expect_err("the fleet is full");

        assert!(
            matches!(
                refused,
                CoreError::Shape(crate::dataplane::shape::ShapeError::FleetCapReached {
                    cap: 6,
                    in_use: 5,
                    adding: 2
                })
            ),
            "{refused}"
        );
    }

    #[tokio::test]
    async fn a_starter_deployment_without_platform_clusters_is_refused_and_writes_nothing() {
        let mut mock_repo = no_live_deployments();
        mock_repo.expect_insert().never();
        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        mock_dataplane_repo.expect_save().never();

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );

        let refused = service
            .create_deployment(caller(), starter_command())
            .await
            .expect_err("nothing to build in");

        assert!(
            matches!(refused, CoreError::ProvisioningUnavailable { .. }),
            "{refused}"
        );
    }

    #[tokio::test]
    async fn a_starter_plane_whose_deployment_could_not_be_recorded_is_marked_failed() {
        let mut mock_repo = no_live_deployments();
        mock_repo.expect_insert().times(1).returning(|_| {
            Box::pin(async {
                Err(CoreError::DatabaseError {
                    message: "down".to_string(),
                })
            })
        });

        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        with_nodes_in_use(&mut mock_dataplane_repo, 0);
        let mut saves = mockall::Sequence::new();
        mock_dataplane_repo
            .expect_save()
            .times(1)
            .in_sequence(&mut saves)
            .withf(|plane| plane.status == DataPlaneStatus::Provisioning)
            .returning(|_| Box::pin(async { Ok(()) }));
        mock_dataplane_repo
            .expect_save()
            .times(1)
            .in_sequence(&mut saves)
            .withf(|plane| {
                plane.status == DataPlaneStatus::Failed
                    && matches!(plane.allocation, DataPlaneAllocation::Exclusive { .. })
            })
            .returning(|_| Box::pin(async { Ok(()) }));

        let result = starter_service(mock_repo, mock_dataplane_repo)
            .create_deployment(caller(), starter_command())
            .await;

        assert!(matches!(result, Err(CoreError::DatabaseError { .. })));
    }

    #[tokio::test]
    async fn a_retired_dedicated_offer_without_a_registered_plane_is_still_unavailable() {
        let mut mock_repo = no_live_deployments();
        mock_repo.expect_insert().times(0);

        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        mock_dataplane_repo
            .expect_find_dedicated_for_organisation()
            .times(1)
            .returning(|_, _| Box::pin(async { Ok(None) }));
        mock_dataplane_repo.expect_save().times(0);

        let refused = starter_service(mock_repo, mock_dataplane_repo)
            .create_deployment(caller(), command_for("fr-par", DataPlaneMode::Dedicated))
            .await
            .expect_err("no plane is built for a private deployment");

        assert!(matches!(refused, CoreError::ProvisioningUnavailable { .. }));
    }

    #[tokio::test]
    async fn a_plane_that_could_not_be_saved_stops_the_creation() {
        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        mock_dataplane_repo.expect_save().times(1).returning(|_| {
            Box::pin(async {
                Err(CoreError::DatabaseError {
                    message: "down".to_string(),
                })
            })
        });

        let service = DeploymentServiceImpl::new(
            no_live_deployments(),
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );

        let result = service
            .create_deployment(caller(), customer_cloud_command())
            .await;

        assert!(matches!(result, Err(CoreError::DatabaseError { .. })));
    }

    /// A dedicated deployment with no plane of its own is refused, naming the
    /// region and the way forward, and nothing is saved: this installation
    /// builds no cluster on this path.
    #[tokio::test]
    async fn a_dedicated_deployment_with_no_existing_plane_is_refused_naming_the_region() {
        let organisation_id = OrganisationId(Uuid::new_v4());

        let mut mock_repo = no_live_deployments();
        mock_repo.expect_insert().times(0);

        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        mock_dataplane_repo
            .expect_find_dedicated_for_organisation()
            .times(1)
            .returning(|_, _| Box::pin(async { Ok(None) }));
        mock_dataplane_repo.expect_save().times(0);

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );

        let mut command = command_for("eu-west", DataPlaneMode::Dedicated);
        command.organisation_id = organisation_id;

        let refused = service
            .create_deployment(caller(), command)
            .await
            .expect_err("no cluster is built on this path");

        let CoreError::ProvisioningUnavailable { reason } = refused else {
            panic!("got {refused}");
        };
        assert!(reason.contains("'eu-west'"), "{reason}");
        assert!(reason.contains("register a data plane"), "{reason}");
    }

    /// The double-provisioning bug this ordering exists to prevent: without
    /// looking for an existing dedicated data plane first, a second
    /// deployment for the same organisation would provision a second
    /// cluster.
    #[tokio::test]
    async fn a_second_dedicated_deployment_does_not_provision_a_second_cluster() {
        let organisation_id = OrganisationId(Uuid::new_v4());
        let capacity = Capacity::new(4_000, 8_192, 100).unwrap();

        let mut mock_repo = no_live_deployments();
        mock_repo
            .expect_insert()
            .times(1)
            .returning(|_| Box::pin(async { Ok(()) }));
        mock_repo
            .expect_list_by_dataplane()
            .times(1)
            .returning(|_| Box::pin(async { Ok(Vec::new()) }));

        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        mock_dataplane_repo
            .expect_find_dedicated_for_organisation()
            .times(1)
            .returning(move |_, _| {
                let dataplane = dedicated_dataplane(organisation_id, capacity);
                Box::pin(async move { Ok(Some(dataplane)) })
            });
        mock_dataplane_repo.expect_save().times(0);

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );

        let mut command = command_for("eu-west", DataPlaneMode::Dedicated);
        command.organisation_id = organisation_id;

        let result = service.create_deployment(caller(), command).await;

        assert!(result.is_ok());
    }

    /// A dedicated plane whose provisioning failed, that an operator disabled,
    /// or that is draining will not run what is put on it. Accepting the
    /// deployment anyway would leave it `Pending` for ever with nothing on the
    /// deployment itself to explain why -- and provisioning a second cluster
    /// instead would leave the organisation paying for two.
    #[tokio::test]
    async fn a_dedicated_plane_that_cannot_serve_is_refused_rather_than_silently_accepted() {
        for status in [
            DataPlaneStatus::Failed,
            DataPlaneStatus::Disabled,
            DataPlaneStatus::Draining,
        ] {
            let organisation_id = OrganisationId(Uuid::new_v4());
            let capacity = Capacity::new(4_000, 8_192, 100).unwrap();

            let mut mock_repo = no_live_deployments();
            mock_repo.expect_insert().times(0);
            // The capacity sum is never reached: a plane that cannot serve is
            // refused before its room is even counted.
            mock_repo.expect_list_by_dataplane().times(0);

            let mut mock_dataplane_repo = MockDataPlaneRepository::new();
            mock_dataplane_repo
                .expect_find_dedicated_for_organisation()
                .times(1)
                .returning(move |_, _| {
                    let mut dataplane = dedicated_dataplane(organisation_id, capacity);
                    dataplane.status = status;
                    Box::pin(async move { Ok(Some(dataplane)) })
                });
            mock_dataplane_repo.expect_save().times(0);

            let service = DeploymentServiceImpl::new(
                mock_repo,
                StubUserRepository,
                mock_dataplane_repo,
                organisations_on(crate::organisation::value_objects::Plan::Enterprise),
                windows(),
                Allowed,
                InMemoryQuotas::default(),
                InMemoryOffers::default(),
            );

            let mut command = command_for("eu-west", DataPlaneMode::Dedicated);
            command.organisation_id = organisation_id;

            let result = service.create_deployment(caller(), command).await;

            assert!(
                matches!(result, Err(CoreError::NoDataPlaneAvailable { .. })),
                "{status:?} must not accept placement"
            );
        }
    }

    /// #78: the trust `Provisioning` gets has an upper bound.
    ///
    /// A plane that entered `Provisioning` and never came up kept accepting
    /// every dedicated deployment its organisation created, for ever, each one
    /// waiting on a Herald that was never coming. Refusing is not a worse
    /// outcome than that -- it is the only one that says what happened.
    #[tokio::test]
    async fn a_dedicated_plane_that_never_came_up_stops_accepting_deployments() {
        let organisation_id = OrganisationId(Uuid::new_v4());
        let capacity = Capacity::new(4_000, 8_192, 100).unwrap();

        let mut mock_repo = no_live_deployments();
        mock_repo.expect_insert().times(0);
        mock_repo.expect_list_by_dataplane().times(0);

        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        mock_dataplane_repo
            .expect_find_dedicated_for_organisation()
            .times(1)
            .returning(move |_, _| {
                let mut dataplane = dedicated_dataplane(organisation_id, capacity);
                dataplane.created_at = Utc::now() - Duration::hours(4);
                Box::pin(async move { Ok(Some(dataplane)) })
            });
        // Provisioning a second cluster instead would leave the organisation
        // paying for two, neither of which works.
        mock_dataplane_repo.expect_save().times(0);

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );

        let mut command = command_for("eu-west", DataPlaneMode::Dedicated);
        command.organisation_id = organisation_id;

        let result = service.create_deployment(caller(), command).await;

        assert!(
            matches!(result, Err(CoreError::NoDataPlaneAvailable { .. })),
            "a plane stuck provisioning must not absorb the deployment"
        );
    }

    /// The other half of the rule above: `Provisioning` and `Active` do
    /// accept. Provisioning especially -- it is the state every dedicated
    /// plane passes through between being created and its Herald reporting in,
    /// so refusing it would make the first deployment on an organisation's own
    /// cluster impossible.
    #[tokio::test]
    async fn a_dedicated_plane_that_is_provisioning_or_active_still_accepts_placement() {
        for status in [DataPlaneStatus::Provisioning, DataPlaneStatus::Active] {
            let organisation_id = OrganisationId(Uuid::new_v4());
            let capacity = Capacity::new(4_000, 8_192, 100).unwrap();

            let mut mock_repo = no_live_deployments();
            mock_repo
                .expect_insert()
                .times(1)
                .returning(|_| Box::pin(async { Ok(()) }));
            mock_repo
                .expect_list_by_dataplane()
                .times(1)
                .returning(|_| Box::pin(async { Ok(Vec::new()) }));

            let mut mock_dataplane_repo = MockDataPlaneRepository::new();
            mock_dataplane_repo
                .expect_find_dedicated_for_organisation()
                .times(1)
                .returning(move |_, _| {
                    let mut dataplane = dedicated_dataplane(organisation_id, capacity);
                    dataplane.status = status;
                    Box::pin(async move { Ok(Some(dataplane)) })
                });

            let service = DeploymentServiceImpl::new(
                mock_repo,
                StubUserRepository,
                mock_dataplane_repo,
                organisations_on(crate::organisation::value_objects::Plan::Enterprise),
                windows(),
                Allowed,
                InMemoryQuotas::default(),
                InMemoryOffers::default(),
            );

            let mut command = command_for("eu-west", DataPlaneMode::Dedicated);
            command.organisation_id = organisation_id;

            assert!(
                service.create_deployment(caller(), command).await.is_ok(),
                "{status:?} must accept placement"
            );
        }
    }

    /// Dedicated placement has nowhere else to send an overflowing
    /// deployment -- it is that organisation's cluster or nothing -- so a
    /// full dedicated plane is reported the same way a full shared one is,
    /// rather than triggering a second cluster.
    #[tokio::test]
    async fn a_dedicated_plane_without_room_is_reported_as_full_instead_of_provisioning_again() {
        let organisation_id = OrganisationId(Uuid::new_v4());
        // Exactly the default deployment size -- one already placed leaves no
        // room for another of the same size.
        let capacity = Capacity::new(500, 1_024, 1).unwrap();

        let mut mock_repo = no_live_deployments();
        mock_repo
            .expect_list_by_dataplane()
            .times(1)
            .returning(move |dataplane_id| {
                let mut deployment =
                    sample_deployment(DeploymentId(Uuid::new_v4()), organisation_id);
                deployment.dataplane_id = *dataplane_id;
                Box::pin(async move { Ok(vec![deployment]) })
            });

        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        mock_dataplane_repo
            .expect_find_dedicated_for_organisation()
            .times(1)
            .returning(move |_, _| {
                let dataplane = dedicated_dataplane(organisation_id, capacity);
                Box::pin(async move { Ok(Some(dataplane)) })
            });

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );

        let mut command = command_for("eu-west", DataPlaneMode::Dedicated);
        command.organisation_id = organisation_id;

        let result = service.create_deployment(caller(), command).await;

        match result {
            Err(CoreError::NoDataPlaneAvailable { region, mode }) => {
                assert_eq!(region, "eu-west");
                assert_eq!(mode, "dedicated");
            }
            other => panic!("expected NoDataPlaneAvailable, got {other:?}"),
        }
    }

    /// #270's acceptance in full: a plane at its count refuses placement with
    /// resources to spare, and the refusal says the count is why rather than
    /// the generic "no room" a resource shortage would give.
    #[tokio::test]
    async fn a_dedicated_plane_at_its_deployment_limit_names_the_count() {
        let organisation_id = OrganisationId(Uuid::new_v4());
        // Plenty by every resource measure -- the count is the only thing
        // standing in the way.
        let capacity = Capacity::new(4_000, 8_192, 100)
            .unwrap()
            .with_max_deployments(1)
            .expect("non-zero bound");

        let mut mock_repo = no_live_deployments();
        mock_repo
            .expect_list_by_dataplane()
            .times(1)
            .returning(move |dataplane_id| {
                let mut deployment =
                    sample_deployment(DeploymentId(Uuid::new_v4()), organisation_id);
                deployment.dataplane_id = *dataplane_id;
                Box::pin(async move { Ok(vec![deployment]) })
            });

        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        mock_dataplane_repo
            .expect_find_dedicated_for_organisation()
            .times(1)
            .returning(move |_, _| {
                let dataplane = dedicated_dataplane(organisation_id, capacity);
                Box::pin(async move { Ok(Some(dataplane)) })
            });

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );

        let mut command = command_for("eu-west", DataPlaneMode::Dedicated);
        command.organisation_id = organisation_id;

        let result = service.create_deployment(caller(), command).await;

        match result {
            Err(CoreError::DataPlaneAtDeploymentLimit { region, mode }) => {
                assert_eq!(region, "eu-west");
                assert_eq!(mode, "dedicated");
            }
            other => panic!("expected DataPlaneAtDeploymentLimit, got {other:?}"),
        }
    }

    /// A plane with no count bound behaves exactly as it did before this
    /// issue -- the other half of #270's acceptance.
    #[tokio::test]
    async fn a_dedicated_plane_with_no_count_bound_accepts_as_many_as_resources_allow() {
        let organisation_id = OrganisationId(Uuid::new_v4());
        let capacity = Capacity::new(4_000, 8_192, 100).unwrap();

        let mut mock_repo = no_live_deployments();
        mock_repo
            .expect_list_by_dataplane()
            .times(1)
            .returning(move |dataplane_id| {
                let mut deployment =
                    sample_deployment(DeploymentId(Uuid::new_v4()), organisation_id);
                deployment.dataplane_id = *dataplane_id;
                Box::pin(async move { Ok(vec![deployment]) })
            });
        mock_repo
            .expect_insert()
            .times(1)
            .returning(|_| Box::pin(async { Ok(()) }));

        let mut mock_dataplane_repo = MockDataPlaneRepository::new();
        mock_dataplane_repo
            .expect_find_dedicated_for_organisation()
            .times(1)
            .returning(move |_, _| {
                let dataplane = dedicated_dataplane(organisation_id, capacity);
                Box::pin(async move { Ok(Some(dataplane)) })
            });

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            mock_dataplane_repo,
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );

        let mut command = command_for("eu-west", DataPlaneMode::Dedicated);
        command.organisation_id = organisation_id;

        let result = service.create_deployment(caller(), command).await;

        assert!(result.is_ok(), "no count bound must not refuse anything");
    }

    fn upgrading_deployment() -> Deployment {
        let mut deployment =
            sample_deployment(DeploymentId(Uuid::new_v4()), OrganisationId(Uuid::new_v4()));
        deployment.status = DeploymentStatus::Upgrading;
        deployment
    }

    /// An upgrade rewrites the instance in place. A delete landing halfway
    /// through leaves resources nobody is tracking, so it waits.
    #[tokio::test]
    async fn a_deployment_being_upgraded_refuses_a_delete() {
        let mut mock_repo = no_live_deployments();
        mock_repo
            .expect_get_for_update()
            .returning(|_| Box::pin(async { Ok(Some(upgrading_deployment())) }));
        mock_repo.expect_delete().times(0);

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            MockDataPlaneRepository::new(),
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );

        let error = service
            .delete_deployment(DeploymentId(Uuid::new_v4()))
            .await
            .expect_err("an upgrade is in flight");

        assert!(matches!(error, CoreError::DeploymentBusy { .. }));
    }

    /// Same rule on the organisation-scoped path, which is the one the API
    /// actually calls.
    #[tokio::test]
    async fn a_deployment_being_upgraded_refuses_a_delete_for_its_organisation() {
        // The same deployment every time, because this path checks ownership
        // before anything else and a fresh organisation id would fail there
        // instead, passing the test for the wrong reason.
        let deployment = upgrading_deployment();
        let organisation_id = deployment.organisation_id;
        let deployment_id = deployment.id;

        let mut mock_repo = no_live_deployments();
        mock_repo.expect_get_for_update().returning(move |_| {
            let deployment = deployment.clone();
            Box::pin(async move { Ok(Some(deployment)) })
        });
        mock_repo.expect_delete().times(0);

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            MockDataPlaneRepository::new(),
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );

        let error = service
            .delete_deployment_for_organisation(caller(), organisation_id, deployment_id)
            .await
            .expect_err("an upgrade is in flight");

        assert!(matches!(error, CoreError::DeploymentBusy { .. }));
    }

    /// Resizing mid-upgrade would have the control plane reserve room for a
    /// shape the data plane is not building.
    #[tokio::test]
    async fn a_deployment_being_upgraded_refuses_a_change() {
        let mut mock_repo = no_live_deployments();
        mock_repo
            .expect_get_for_update()
            .returning(|_| Box::pin(async { Ok(Some(upgrading_deployment())) }));
        mock_repo.expect_update().times(0);

        let service = DeploymentServiceImpl::new(
            mock_repo,
            StubUserRepository,
            MockDataPlaneRepository::new(),
            organisations_on(crate::organisation::value_objects::Plan::Enterprise),
            windows(),
            Allowed,
            InMemoryQuotas::default(),
            InMemoryOffers::default(),
        );

        let command = UpdateDeploymentCommand::default()
            .with_name(DeploymentName("renamed".to_string()))
            .expect("a publishable name");

        let error = service
            .update_deployment(DeploymentId(Uuid::new_v4()), command)
            .await
            .expect_err("an upgrade is in flight");

        assert!(matches!(error, CoreError::DeploymentBusy { .. }));
    }

    /// The lock is only for an upgrade. Abandoning a deployment that never
    /// came up is a reasonable thing to want, and a tear-down already refuses
    /// a second one on its own.
    #[tokio::test]
    async fn every_other_state_can_still_be_deleted() {
        for status in [
            DeploymentStatus::Pending,
            DeploymentStatus::InProgress,
            DeploymentStatus::Successful,
            DeploymentStatus::Failed,
        ] {
            let mut mock_repo = no_live_deployments();
            let held = status.clone();
            mock_repo.expect_get_for_update().returning(move |_| {
                let mut deployment =
                    sample_deployment(DeploymentId(Uuid::new_v4()), OrganisationId(Uuid::new_v4()));
                deployment.status = held.clone();
                Box::pin(async move { Ok(Some(deployment)) })
            });
            mock_repo
                .expect_delete()
                .times(1)
                .returning(|_| Box::pin(async { Ok(()) }));

            let service = DeploymentServiceImpl::new(
                mock_repo,
                StubUserRepository,
                MockDataPlaneRepository::new(),
                organisations_on(crate::organisation::value_objects::Plan::Enterprise),
                windows(),
                Allowed,
                InMemoryQuotas::default(),
                InMemoryOffers::default(),
            );

            assert!(
                service
                    .delete_deployment(DeploymentId(Uuid::new_v4()))
                    .await
                    .is_ok(),
                "{status:?} must still be deletable"
            );
        }
    }
    /// The gap this policy was added for. Before it, these four answered
    /// anybody who asked -- not a member, not the owner, nothing.
    mod nobody_may_touch_what_they_have_no_right_to {
        use super::*;

        fn refusing() -> impl DeploymentService {
            DeploymentServiceImpl::new(
                no_live_deployments(),
                StubUserRepository,
                MockDataPlaneRepository::new(),
                organisations_on(crate::organisation::value_objects::Plan::Enterprise),
                windows(),
                Refused,
                InMemoryQuotas::default(),
                InMemoryOffers::default(),
            )
        }

        #[tokio::test]
        async fn reading_one_is_refused() {
            let error = refusing()
                .get_deployment_for_organisation(
                    caller(),
                    OrganisationId(Uuid::new_v4()),
                    DeploymentId(Uuid::new_v4()),
                )
                .await
                .expect_err("no right to look");

            assert!(matches!(error, CoreError::PermissionDenied { .. }));
        }

        /// Refused before the read, so the answer says nothing about whether
        /// that deployment exists.
        #[tokio::test]
        async fn listing_them_is_refused() {
            let error = refusing()
                .list_deployments_by_organisation(caller(), OrganisationId(Uuid::new_v4()))
                .await
                .expect_err("no right to look");

            assert!(matches!(error, CoreError::PermissionDenied { .. }));
        }

        #[tokio::test]
        async fn changing_one_is_refused() {
            let error = refusing()
                .update_deployment_for_organisation(
                    caller(),
                    OrganisationId(Uuid::new_v4()),
                    DeploymentId(Uuid::new_v4()),
                    UpdateDeploymentCommand::new(),
                )
                .await
                .expect_err("no right to change");

            assert!(matches!(error, CoreError::PermissionDenied { .. }));
        }

        /// The one that cannot be undone.
        #[tokio::test]
        async fn tearing_one_down_is_refused() {
            let error = refusing()
                .delete_deployment_for_organisation(
                    caller(),
                    OrganisationId(Uuid::new_v4()),
                    DeploymentId(Uuid::new_v4()),
                )
                .await
                .expect_err("no right to delete");

            assert!(matches!(error, CoreError::PermissionDenied { .. }));
        }
    }

    mod the_owner_sees_why_a_cluster_is_not_ready {
        use super::*;
        use crate::dataplane::{
            cloud_provider::{
                ControlPlaneKind, ControlPlaneOffer, ControlPlaneOfferId, Money, NodeType,
            },
            cluster_profile::{ClusterMode, ClusterProfile, Replication},
        };
        use crate::deployments::provisioning::ProvisioningStatus;

        fn customer_distribution() -> Distribution {
            Distribution::CustomerCloud {
                credential_id: CloudCredentialId(Uuid::new_v4()),
                profile: ClusterProfile::restore(
                    ClusterMode::Dev,
                    ControlPlaneOffer {
                        id: ControlPlaneOfferId::new("mutualized"),
                        kind: ControlPlaneKind::Mutualized,
                        monthly_price: Money::ZERO,
                    },
                    NodeType::new("small"),
                    1,
                    1,
                    Replication::new(1).expect("one replica"),
                )
                .expect("a profile"),
            }
        }

        fn service_over(
            deployment: Deployment,
            plane: Option<DataPlane>,
        ) -> impl DeploymentService {
            let mut deployments = MockDeploymentRepository::new();
            deployments.expect_get_by_id().returning(move |_| {
                let deployment = deployment.clone();
                Box::pin(async move { Ok(Some(deployment)) })
            });
            let mut planes = MockDataPlaneRepository::new();
            if let Some(plane) = plane {
                planes.expect_find_by_id().returning(move |_| {
                    let plane = plane.clone();
                    Box::pin(async move { Ok(Some(plane)) })
                });
            }

            DeploymentServiceImpl::new(
                deployments,
                StubUserRepository,
                planes,
                organisations_on(crate::organisation::value_objects::Plan::Enterprise),
                windows(),
                Allowed,
                InMemoryQuotas::default(),
                InMemoryOffers::default(),
            )
        }

        fn customer_deployment(organisation_id: OrganisationId) -> Deployment {
            let mut deployment = sample_deployment(DeploymentId(Uuid::new_v4()), organisation_id);
            deployment.kind = DeploymentKind::Ferriskey;
            deployment.distribution = customer_distribution();
            deployment
        }

        fn exclusive_deployment(organisation_id: OrganisationId) -> Deployment {
            sample_deployment(DeploymentId(Uuid::new_v4()), organisation_id)
        }

        fn exclusive_plane(deployment: &Deployment) -> DataPlane {
            let mut plane = sample_dataplane();
            plane.allocation = DataPlaneAllocation::Exclusive {
                organisation_id: deployment.organisation_id,
                deployment_id: deployment.id,
            };
            plane.blueprint = Some(crate::dataplane::blueprint::ClusterBlueprint::Starter);
            plane
        }

        #[tokio::test]
        async fn a_cluster_still_being_built_is_provisioning() {
            let organisation = OrganisationId(Uuid::new_v4());
            let deployment = customer_deployment(organisation);
            let id = deployment.id;
            let mut plane = sample_dataplane();
            plane.allocation = DataPlaneAllocation::Customer {
                organisation_id: organisation,
                deployment_id: id,
                credential_id: CloudCredentialId(Uuid::new_v4()),
            };
            plane.status = DataPlaneStatus::Provisioning;

            let seen = service_over(deployment, Some(plane))
                .get_provisioning_for_organisation(caller(), organisation, id)
                .await
                .expect("readable")
                .expect("shown")
                .provisioning;

            assert_eq!(seen.status, ProvisioningStatus::Provisioning);
            assert_eq!(seen.failure_reason, None);
        }

        #[tokio::test]
        async fn a_failed_cluster_carries_the_readable_reason() {
            let organisation = OrganisationId(Uuid::new_v4());
            let deployment = customer_deployment(organisation);
            let id = deployment.id;
            let mut plane = sample_dataplane();
            plane.allocation = DataPlaneAllocation::Customer {
                organisation_id: organisation,
                deployment_id: id,
                credential_id: CloudCredentialId(Uuid::new_v4()),
            };
            plane.fail("the provider quota in this account does not allow this cluster");

            let seen = service_over(deployment, Some(plane))
                .get_provisioning_for_organisation(caller(), organisation, id)
                .await
                .expect("readable")
                .expect("shown")
                .provisioning;

            assert_eq!(seen.status, ProvisioningStatus::Failed);
            assert_eq!(
                seen.failure_reason.as_deref(),
                Some("the provider quota in this account does not allow this cluster")
            );
        }

        #[tokio::test]
        async fn an_exclusive_plane_being_built_is_creating_infrastructure() {
            let organisation = OrganisationId(Uuid::new_v4());
            let deployment = exclusive_deployment(organisation);
            let id = deployment.id;
            let mut plane = exclusive_plane(&deployment);
            plane.status = DataPlaneStatus::Provisioning;

            let seen = service_over(deployment, Some(plane))
                .get_provisioning_for_organisation(caller(), organisation, id)
                .await
                .expect("readable")
                .expect("shown");

            assert_eq!(seen.provisioning.status, ProvisioningStatus::Provisioning);
            assert_eq!(
                seen.provisioning.step,
                Some(crate::deployments::provisioning::ProvisioningStep::CreatingInfrastructure)
            );
            assert_eq!(seen.egress_address, None);
        }

        /// @spec-offers-22
        #[tokio::test]
        async fn a_failed_exclusive_plane_shows_failed_with_its_reason() {
            let organisation = OrganisationId(Uuid::new_v4());
            let deployment = exclusive_deployment(organisation);
            let id = deployment.id;
            let mut plane = exclusive_plane(&deployment);
            plane.fail("the node pool could not be created");

            let seen = service_over(deployment, Some(plane))
                .get_provisioning_for_organisation(caller(), organisation, id)
                .await
                .expect("readable")
                .expect("shown")
                .provisioning;

            assert_eq!(seen.status, ProvisioningStatus::Failed);
            assert_eq!(
                seen.failure_reason.as_deref(),
                Some("the node pool could not be created")
            );
        }

        #[tokio::test]
        async fn the_egress_address_of_an_exclusive_plane_is_returned_once_it_has_one() {
            let organisation = OrganisationId(Uuid::new_v4());
            let deployment = exclusive_deployment(organisation);
            let id = deployment.id;
            let mut plane = exclusive_plane(&deployment);
            let address: std::net::IpAddr = "51.159.10.20".parse().expect("an address");
            plane.egress_address = Some(address);

            let seen = service_over(deployment, Some(plane))
                .get_provisioning_for_organisation(caller(), organisation, id)
                .await
                .expect("readable")
                .expect("shown");

            assert_eq!(seen.egress_address, Some(address));
        }

        #[tokio::test]
        async fn a_deployment_on_a_shared_plane_shows_nothing() {
            let organisation = OrganisationId(Uuid::new_v4());
            let deployment = sample_deployment(DeploymentId(Uuid::new_v4()), organisation);
            let id = deployment.id;

            let seen = service_over(deployment, Some(sample_dataplane()))
                .get_provisioning_for_organisation(caller(), organisation, id)
                .await
                .expect("readable");

            assert_eq!(seen, None);
        }

        #[tokio::test]
        async fn a_deployment_on_a_dedicated_plane_shows_nothing() {
            let organisation = OrganisationId(Uuid::new_v4());
            let deployment = sample_deployment(DeploymentId(Uuid::new_v4()), organisation);
            let id = deployment.id;
            let plane =
                dedicated_dataplane(organisation, Capacity::new(1, 1, 1).expect("capacity"));

            let seen = service_over(deployment, Some(plane))
                .get_provisioning_for_organisation(caller(), organisation, id)
                .await
                .expect("readable");

            assert_eq!(seen, None);
        }

        #[tokio::test]
        async fn somebody_else_organisation_learns_nothing() {
            let deployment = customer_deployment(OrganisationId(Uuid::new_v4()));
            let id = deployment.id;

            let error = service_over(deployment, Some(sample_dataplane()))
                .get_provisioning_for_organisation(caller(), OrganisationId(Uuid::new_v4()), id)
                .await
                .expect_err("not theirs");

            assert!(matches!(error, CoreError::DeploymentNotFound { .. }));
        }

        #[tokio::test]
        async fn a_caller_who_may_not_view_deployments_is_refused() {
            let error = DeploymentServiceImpl::new(
                no_live_deployments(),
                StubUserRepository,
                MockDataPlaneRepository::new(),
                organisations_on(crate::organisation::value_objects::Plan::Enterprise),
                windows(),
                Refused,
                InMemoryQuotas::default(),
                InMemoryOffers::default(),
            )
            .get_provisioning_for_organisation(
                caller(),
                OrganisationId(Uuid::new_v4()),
                DeploymentId(Uuid::new_v4()),
            )
            .await
            .expect_err("no right to look");

            assert!(matches!(error, CoreError::PermissionDenied { .. }));
        }
    }

    mod free {
        use super::*;
        use crate::organisation::value_objects::Plan;

        fn a_free_command(name: &str) -> CreateDeploymentCommand {
            CreateDeploymentCommand::new(
                OrganisationId(Uuid::nil()),
                DeploymentName(name.to_string()),
                DeploymentKind::Ferriskey,
                crate::version::Version::new(26, 0, 1),
                UserId(Uuid::from_u128(9)),
                crate::deployments::environment::Environment::Production,
                Region::new("fr-par"),
                Offer::Free,
            )
            .expect("a creatable name")
        }

        fn holding(live: Vec<Deployment>) -> MockDeploymentRepository {
            let mut deployments = MockDeploymentRepository::new();
            deployments
                .expect_list_by_organisation()
                .returning(move |_| {
                    let live = live.clone();
                    Box::pin(async move { Ok(live) })
                });
            deployments
        }

        fn service(
            deployments: MockDeploymentRepository,
            dataplanes: MockDataPlaneRepository,
            plan: Plan,
        ) -> DeploymentServiceImpl<
            MockDeploymentRepository,
            StubUserRepository,
            MockDataPlaneRepository,
            crate::organisation::ports::MockOrganisationRepository,
            Allowed,
            InMemoryQuotas,
            InMemoryOffers,
        > {
            DeploymentServiceImpl::new(
                deployments,
                StubUserRepository,
                dataplanes,
                organisations_on(plan),
                windows(),
                Allowed,
                InMemoryQuotas::default(),
                InMemoryOffers::default(),
            )
        }

        fn service_with(
            deployments: MockDeploymentRepository,
            dataplanes: MockDataPlaneRepository,
            plan: Plan,
            quotas: InMemoryQuotas,
            offers: InMemoryOffers,
        ) -> DeploymentServiceImpl<
            MockDeploymentRepository,
            StubUserRepository,
            MockDataPlaneRepository,
            crate::organisation::ports::MockOrganisationRepository,
            Allowed,
            InMemoryQuotas,
            InMemoryOffers,
        > {
            DeploymentServiceImpl::new(
                deployments,
                StubUserRepository,
                dataplanes,
                organisations_on(plan),
                windows(),
                Allowed,
                quotas,
                offers,
            )
        }

        fn live(count: usize) -> Vec<Deployment> {
            (0..count)
                .map(|_| {
                    sample_deployment(DeploymentId(Uuid::new_v4()), OrganisationId(Uuid::nil()))
                })
                .collect()
        }

        /// @spec-pilot-1
        #[tokio::test]
        async fn an_override_of_two_allows_a_second_deployment_and_refuses_a_third() {
            use crate::quotas::{OrganisationQuotaKind, Quota};

            let quotas = || {
                InMemoryQuotas::default().with_organisation_kind(
                    OrganisationId(Uuid::nil()),
                    OrganisationQuotaKind::Deployments,
                    Quota::Limited(2),
                )
            };
            let mut deployments = holding(live(1));
            deployments
                .expect_insert()
                .times(1)
                .returning(|_| Box::pin(async { Ok(()) }));

            service_with(
                deployments,
                a_plane_with_room(),
                Plan::Free,
                quotas(),
                InMemoryOffers::default(),
            )
            .create_deployment(caller(), a_free_command("second"))
            .await
            .expect("the override makes room for a second");

            let mut deployments = holding(live(2));
            deployments.expect_insert().never();
            let refused = service_with(
                deployments,
                MockDataPlaneRepository::new(),
                Plan::Free,
                quotas(),
                InMemoryOffers::default(),
            )
            .create_deployment(caller(), a_free_command("third"))
            .await
            .expect_err("two held");

            assert!(
                matches!(
                    refused,
                    CoreError::OrganisationLimitReached {
                        ref limit_type,
                        max: 2,
                        current: 2,
                    } if limit_type == "deployments"
                ),
                "{refused}"
            );
        }

        /// @offer-editor-A7
        #[tokio::test]
        async fn an_editor_offer_limit_of_one_allows_the_first_deployment_and_refuses_the_second() {
            let tier = crate::billing::Tier {
                limits: crate::billing::TierLimits {
                    deployments: Some(1),
                    ..crate::billing::TierLimits::default()
                },
                ..a_catalogue_tier(Offer::Free)
            };
            let command = |name: &str| {
                a_free_command(name)
                    .subscribed_to(&tier)
                    .expect("a shared offer suits ferriskey")
            };

            let mut deployments = holding(live(0));
            deployments
                .expect_insert()
                .times(1)
                .returning(|_| Box::pin(async { Ok(()) }));
            service_with(
                deployments,
                a_plane_with_room(),
                Plan::Enterprise,
                InMemoryQuotas::default(),
                InMemoryOffers::default(),
            )
            .create_deployment(caller(), command("first"))
            .await
            .expect("the first deployment fits the offer");

            let mut deployments = holding(live(1));
            deployments.expect_insert().never();
            let refused = service_with(
                deployments,
                MockDataPlaneRepository::new(),
                Plan::Enterprise,
                InMemoryQuotas::default(),
                InMemoryOffers::default(),
            )
            .create_deployment(caller(), command("second"))
            .await
            .expect_err("one held");

            assert!(
                matches!(
                    refused,
                    CoreError::OrganisationLimitReached {
                        ref limit_type,
                        max: 1,
                        current: 1,
                    } if limit_type == "deployments"
                ),
                "{refused}"
            );
        }

        /// @offer-editor-A11
        #[tokio::test]
        async fn a_legacy_tier_keeps_the_plan_constant() {
            let tier = crate::billing::Tier {
                legacy: true,
                limits: crate::billing::TierLimits {
                    deployments: Some(1),
                    ..crate::billing::TierLimits::default()
                },
                ..a_catalogue_tier(Offer::Free)
            };

            assert_eq!(
                a_free_command("legacy")
                    .subscribed_to(&tier)
                    .expect("a shared offer suits ferriskey")
                    .editor_limits(),
                None
            );
        }

        #[tokio::test]
        async fn a_paying_organisation_is_counted_against_deployments_whatever_the_offer() {
            let mut command = a_free_command("acme");
            command.offer = Offer::Standard;
            let mut deployments = holding(live(5));
            deployments.expect_insert().never();

            let refused = service(deployments, MockDataPlaneRepository::new(), Plan::Starter)
                .create_deployment(caller(), command)
                .await
                .expect_err("the starter plan holds five");

            assert!(
                matches!(
                    refused,
                    CoreError::OrganisationLimitReached {
                        ref limit_type,
                        max: 5,
                        current: 5,
                    } if limit_type == "deployments"
                ),
                "{refused}"
            );
        }

        /// @spec-pilot-4
        #[tokio::test]
        async fn an_offer_opened_for_the_organisation_is_placed_and_a_cleared_one_is_refused() {
            let sandbox = || {
                let mut command = a_free_command("acme");
                command.offer = Offer::Sandbox;
                command
            };
            let mut deployments = no_live_deployments();
            deployments
                .expect_insert()
                .times(1)
                .returning(|_| Box::pin(async { Ok(()) }));

            let created = service_with(
                deployments,
                a_plane_with_room(),
                Plan::Free,
                InMemoryQuotas::default(),
                InMemoryOffers::default().with(OrganisationId(Uuid::nil()), Offer::Sandbox, true),
            )
            .create_deployment(caller(), sandbox())
            .await
            .expect("opened for this organisation");
            assert_eq!(created.offer, Some(Offer::Sandbox));

            let refused = service(
                no_live_deployments(),
                MockDataPlaneRepository::new(),
                Plan::Free,
            )
            .create_deployment(caller(), sandbox())
            .await
            .expect_err("closed again");
            assert!(matches!(refused, CoreError::OfferNotOpenToPlan { .. }));
        }

        #[tokio::test]
        async fn an_override_can_close_an_offer_the_plan_opens() {
            let mut command = a_free_command("acme");
            command.offer = Offer::Standard;

            let refused = service_with(
                no_live_deployments(),
                MockDataPlaneRepository::new(),
                Plan::Starter,
                InMemoryQuotas::default(),
                InMemoryOffers::default().with(OrganisationId(Uuid::nil()), Offer::Standard, false),
            )
            .create_deployment(caller(), command)
            .await
            .expect_err("closed for this organisation");

            assert!(matches!(refused, CoreError::OfferNotOpenToPlan { .. }));
        }

        fn a_plane_with_room() -> MockDataPlaneRepository {
            let mut dataplanes = MockDataPlaneRepository::new();
            dataplanes.expect_find_available().returning(|request| {
                assert_eq!(request.mode, DataPlaneMode::Shared);
                let dataplane = sample_dataplane();
                Box::pin(async move { Ok(Some(dataplane)) })
            });
            dataplanes
        }

        /// @spec-free-1
        #[tokio::test]
        async fn a_free_deployment_is_placed_on_a_shared_data_plane_with_the_free_size() {
            let mut deployments = holding(Vec::new());
            deployments
                .expect_insert()
                .times(1)
                .returning(|_| Box::pin(async { Ok(()) }));

            let created = service(deployments, a_plane_with_room(), Plan::Free)
                .create_deployment(caller(), a_free_command("My Tenant"))
                .await
                .expect("placed like any other shared offer");

            assert_eq!(created.distribution, Distribution::Shared);
            assert_eq!(created.offer, Some(Offer::Free));
            assert_eq!(created.resources, Offer::Free.resources());
            assert_eq!(
                created.topology,
                crate::deployments::topology::Topology::SINGLE
            );
            assert_eq!(created.status, DeploymentStatus::Pending);
        }

        /// @spec-free-5
        #[tokio::test]
        async fn a_free_organisation_holding_a_live_deployment_cannot_create_a_second() {
            let mut held =
                sample_deployment(DeploymentId(Uuid::new_v4()), OrganisationId(Uuid::nil()));
            held.deleted_at = None;
            let mut deployments = holding(vec![held]);
            deployments.expect_insert().never();
            let mut dataplanes = MockDataPlaneRepository::new();
            dataplanes.expect_find_available().never();

            let refused = service(deployments, dataplanes, Plan::Free)
                .create_deployment(caller(), a_free_command("acme"))
                .await
                .expect_err("one deployment on the free tier");

            assert!(
                matches!(
                    refused,
                    CoreError::OrganisationLimitReached {
                        max: 1,
                        current: 1,
                        ..
                    }
                ),
                "{refused}"
            );
        }

        #[tokio::test]
        async fn a_deployment_being_deleted_does_not_count_against_the_limit() {
            let mut leaving =
                sample_deployment(DeploymentId(Uuid::new_v4()), OrganisationId(Uuid::nil()));
            leaving.status = DeploymentStatus::Deleting;
            leaving.deleted_at = Some(Utc::now());
            let mut deployments = holding(vec![leaving]);
            deployments
                .expect_insert()
                .times(1)
                .returning(|_| Box::pin(async { Ok(()) }));

            service(deployments, a_plane_with_room(), Plan::Free)
                .create_deployment(caller(), a_free_command("acme"))
                .await
                .expect("the deleted one is gone");
        }

        #[tokio::test]
        async fn a_paying_organisation_is_refused_the_free_offer() {
            let mut dataplanes = MockDataPlaneRepository::new();
            dataplanes.expect_find_available().never();

            let refused = service(MockDeploymentRepository::new(), dataplanes, Plan::Starter)
                .create_deployment(caller(), a_free_command("acme"))
                .await
                .expect_err("the free offer is for the free tier");

            let CoreError::OfferNotOpenToPlan { opened_by, .. } = refused else {
                panic!("got {refused}");
            };
            assert_eq!(opened_by, "free");
        }

        #[tokio::test]
        async fn a_free_organisation_is_told_which_tier_opens_the_sandbox() {
            let mut command = a_free_command("acme");
            command.offer = Offer::Sandbox;

            let refused = service(
                no_live_deployments(),
                MockDataPlaneRepository::new(),
                Plan::Free,
            )
            .create_deployment(caller(), command)
            .await
            .expect_err("the free tier opens the free offer only");

            let CoreError::OfferNotOpenToPlan { opened_by, .. } = refused else {
                panic!("got {refused}");
            };
            assert_eq!(opened_by, "starter");
        }
    }
}
