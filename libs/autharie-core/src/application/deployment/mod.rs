use autharie_auth::Identity;
use autharie_macros::transactional;
use chrono::Duration;
use serde_json::json;

use autharie_domain::billing::{
    Hosting,
    lifecycle::{SubscriptionLifecycle, TierChoice, TierRequest},
};
use autharie_domain::offers::DatabasePlacement;
use autharie_domain::organisation::ports::OrganisationRepository;
use autharie_postgres::organisation::PostgresOrganisationRepository;

use crate::{
    AutharieService, CoreError,
    action::{
        ActionPayload, ActionSource, ActionTarget, ActionType, ActionVersion, TargetKind,
        commands::RecordActionCommand,
        ports::{ActionRepository, ActionService},
        service::ActionServiceImpl,
    },
    backups::{
        ArchiveDestination, ArchivePrefix, BackupSchedule, StoreEncryption,
        ports::BackupScheduleRepository,
    },
    deployments::{
        Deployment, DeploymentId, DeploymentStatus,
        commands::{CreateDeploymentCommand, UpdateDeploymentCommand},
        distribution::Distribution,
        ports::{DeploymentPolicy, DeploymentRepository, DeploymentService},
        power::{DeploymentPower, DeploymentPowerService, START, STOP},
        provisioning::Provisioning,
        service::DeploymentServiceImpl,
    },
    features::{Feature, service::require_enabled},
    infrastructure::provisioner::LocalClusterProvisioner,
    organisation::OrganisationId,
};
use crate::{
    application::billing::announce::Announcer, infrastructure::role::permissions_in,
    policy::AuthariePolicy,
};
use autharie_domain::user::ports::UserRepository;

/// Where the instance's database runs, always sent.
///
/// Genesis reads an absent field as `managed` so a payload recorded before
/// this field existed still applies, but nothing written now relies on that:
/// a data plane told nothing would build a cluster the free offer exists to
/// avoid. A deployment older than the catalogue has no offer and so has a
/// cluster of its own.
fn database_placement(deployment: &Deployment) -> DatabasePlacement {
    deployment
        .offer
        .map_or(DatabasePlacement::Managed, |offer| offer.database())
}

/// The payload every `deployment.*` action carries.
///
/// One function rather than a literal at each call site, because Genesis
/// deserialises a single `DeploymentPayloadV1` before it looks at the routing
/// key: a delete built from a smaller subset failed on `missing field kind`
/// and was retried until somebody read the log. Two literals could drift
/// again; one cannot.
pub(crate) fn deployment_payload(
    deployment: &Deployment,
    archive: Option<serde_json::Value>,
    hostname: Option<String>,
) -> serde_json::Value {
    let mut payload = json!({
        "deployment_id": deployment.id.0,
        "dataplane_id": deployment.dataplane_id.0,
        "organisation_id": deployment.organisation_id.0,
        "name": deployment.name.0.clone(),
        "kind": deployment.kind.to_string(),
        "version": deployment.version.to_string(),
        "namespace": deployment.namespace.clone(),
        "created_by": deployment.created_by.0,
        // The same numbers that reserved room on the data plane. Genesis used
        // to invent these, so what was reserved and what was deployed were
        // unrelated.
        "cpu_millis": deployment.resources.cpu_millis,
        "memory_mib": deployment.resources.memory_mib,
        "storage_gib": deployment.resources.storage_gib,
        "replicas": deployment.topology.replicas(),
        "database_instances": deployment.topology.database_instances(),
        "database": database_placement(deployment).to_string(),
        "stopped": deployment.status == DeploymentStatus::Stopped,
    });

    if let Some(archive) = archive {
        payload["archive"] = archive;
    }

    if let Some(hostname) = hostname {
        payload["hostname"] = json!(hostname);
    }

    payload
}

/// The hostname [`deployment_payload`] should carry, when this installation
/// has a domain to publish deployments under.
///
/// `None` when there is no domain configured -- Genesis keeps inventing
/// `.autharie.local`, exactly today's behaviour. The same
/// [`crate::dns::hostname_for`] `autharie-ovh` created a record for at
/// placement: every apply after it has to keep saying the same thing or the
/// two drift.
pub(crate) fn deployment_hostname(domain: Option<&str>, deployment: &Deployment) -> Option<String> {
    domain.map(|domain| crate::dns::hostname_for(&deployment.name.0, domain))
}

/// Where this deployment archives, and when.
///
/// The control plane owns the layout, so the destination is computed here and
/// carried rather than rebuilt on the other side: a data plane deriving the
/// prefix itself would be a second implementation of the rule, and an archive
/// written under the wrong prefix is still an archive.
///
/// No method travels. The only one a data plane can carry out is a base backup
/// to the object store, and a field with one possible value reads like a
/// choice. It arrives when the second mechanism does.
pub(crate) fn archive_section(
    destination: &ArchiveDestination,
    encryption: &StoreEncryption,
    schedule: &BackupSchedule,
) -> serde_json::Value {
    json!({
        "destination_path": destination.as_url(),
        "encryption": encryption.as_archive_directive(),
        "schedule": {
            // Local to the zone beside it, never converted here. Converting to
            // UTC once, at write time, freezes the offset that applied that
            // day, and daylight saving moves it twice a year afterwards.
            "cron": schedule.to_cron(),
            "zone": schedule.zone.name(),
            "enabled": schedule.enabled,
        },
    })
}

/// Where a new deployment archives to, if anywhere.
///
/// Not on the customer's own cloud account: the store behind this bucket is the
/// platform's, which a cluster in somebody else's account holds no credentials
/// for and may not even reach. Asking the operator to archive there leaves the
/// instance refused on every pass, and the IAM never starts.
fn archive_destination_for(
    config: &crate::ArchiveConfig,
    deployment: &autharie_domain::deployments::Deployment,
) -> Option<ArchiveDestination> {
    use autharie_domain::deployments::distribution::Distribution;

    match deployment.distribution {
        Distribution::CustomerCloud { .. } => None,
        Distribution::Shared | Distribution::SelfHosted => {
            config.destination_for(deployment.organisation_id, deployment.id)
        }
    }
}

impl AutharieService {
    pub(crate) async fn announce_new_deployment<S, A>(
        &self,
        deployment: &Deployment,
        backup_schedule_repository: S,
        action_repository: A,
    ) -> Result<(), CoreError>
    where
        S: BackupScheduleRepository,
        A: ActionRepository,
    {
        let hostname = deployment_hostname(self.deployment_domain(), deployment);

        // A deployment starts backed up. The alternative is a platform where
        // the first thing anybody learns about backups is that they did not
        // have any -- and where the schedule exists only once somebody has
        // been to the settings screen, which is after the incident.
        //
        // Written only when there is somewhere to archive to. A schedule on an
        // installation with no bucket is a row promising something nothing
        // will carry out.
        let destination = archive_destination_for(self.archive_config(), deployment);
        let archive = match destination {
            None => None,
            Some(destination) => {
                let schedule = BackupSchedule::default_for(
                    deployment.id,
                    deployment.organisation_id,
                    chrono::Utc::now(),
                );
                backup_schedule_repository.save(schedule.clone()).await?;

                Some(archive_section(
                    &destination,
                    self.archive_encryption(),
                    &schedule,
                ))
            }
        };

        // Recorded in the same transaction as the insert: an action that
        // outlives a rolled-back deployment would have Herald publish work for
        // a deployment that does not exist.
        ActionServiceImpl::new(action_repository)
            .record_action(RecordActionCommand::new(
                deployment.id,
                deployment.dataplane_id,
                ActionType("deployment.create".to_string()),
                ActionTarget {
                    kind: TargetKind::Deployment,
                    id: deployment.id.0,
                },
                ActionPayload {
                    data: deployment_payload(deployment, archive, hostname),
                },
                ActionVersion(1),
                ActionSource::User {
                    user_id: deployment.created_by.0,
                },
            ))
            .await?;

        Ok(())
    }
}

impl AutharieService {
    fn refuse_platform_hostname(&self, deployment: &Deployment) -> Result<(), CoreError> {
        let label = deployment.hostname_slug();
        if self.platform_labels().contains(&label) {
            return Err(CoreError::DeploymentNameReserved {
                name: deployment.name.0.clone(),
            });
        }

        Ok(())
    }
}

/// Recorded in the same transaction as the soft delete: an action that
/// outlives a rolled-back deletion would have Genesis tear down resources for
/// a deployment the control plane still considers live.
async fn announce_deletion<A: ActionRepository>(
    deployment: &Deployment,
    action_repository: A,
) -> Result<(), CoreError> {
    ActionServiceImpl::new(action_repository)
        .record_action(RecordActionCommand::new(
            deployment.id,
            deployment.dataplane_id,
            ActionType("deployment.delete".to_string()),
            ActionTarget {
                kind: TargetKind::Deployment,
                id: deployment.id.0,
            },
            ActionPayload {
                data: deployment_payload(deployment, None, None),
            },
            ActionVersion(1),
            ActionSource::System,
        ))
        .await?;

    Ok(())
}

impl DeploymentService for AutharieService {
    #[transactional(
        deployment,
        user,
        data_plane,
        action,
        backup_schedule,
        organisation,
        feature_flag,
        tier,
        subscription,
        billing_account,
        quota,
        offer_override
    )]
    async fn create_deployment(
        &self,
        identity: Identity,
        command: CreateDeploymentCommand,
    ) -> Result<Deployment, CoreError> {
        if matches!(command.distribution(), Distribution::CustomerCloud { .. }) {
            AuthariePolicy::new(permissions_in(&tx))
                .can_create_deployments(identity.clone(), command.organisation_id)
                .await?;
            require_enabled(
                &feature_flag_repository,
                command.organisation_id,
                Feature::CustomerCloud,
            )
            .await?;
        }

        DeploymentPolicy::can_create_deployments(
            &AuthariePolicy::new(permissions_in(&tx)),
            identity.clone(),
            command.organisation_id,
        )
        .await?;

        let organisation = PostgresOrganisationRepository::new(&tx)
            .find_by_id(&command.organisation_id)
            .await?
            .ok_or(CoreError::OrganisationNotFound {
                id: command.organisation_id.0,
            })?;

        let lifecycle = SubscriptionLifecycle::new(
            tier_repository,
            subscription_repository,
            billing_account_repository,
            AuthariePolicy::new(permissions_in(&tx)),
        );

        let choice = lifecycle
            .choose(
                &identity,
                TierRequest {
                    organisation: &organisation,
                    requested: command.tier.as_ref(),
                    offer: command.offer,
                    engine: &command.kind,
                    hosting: Hosting::of(command.distribution()),
                },
            )
            .await?;

        let command = match &choice {
            TierChoice::Catalogue(tier) => command.subscribed_to(tier)?,
            TierChoice::Legacy(_) => command,
        };

        let deployments = DeploymentServiceImpl::new(
            deployment_repository,
            user_repository,
            data_plane_repository,
            organisation_repository,
            LocalClusterProvisioner,
            self.placement_windows(),
            AuthariePolicy::new(permissions_in(&tx)),
            quota_repository,
            offer_override_repository,
        );

        let deployment = deployments.create_deployment(identity, command).await?;
        self.refuse_platform_hostname(&deployment)?;

        self.announce_new_deployment(&deployment, backup_schedule_repository, action_repository)
            .await?;

        lifecycle
            .open(&deployment, choice.tier().terms(), deployment.created_at)
            .await?;

        Ok(deployment)
    }

    #[transactional(deployment, user, data_plane, organisation, quota, offer_override)]
    async fn purgeable_deployments(
        &self,
        retention: Duration,
    ) -> Result<Vec<ArchivePrefix>, CoreError> {
        DeploymentServiceImpl::new(
            deployment_repository,
            user_repository,
            data_plane_repository,
            organisation_repository,
            LocalClusterProvisioner,
            self.placement_windows(),
            AuthariePolicy::new(permissions_in(&tx)),
            quota_repository,
            offer_override_repository,
        )
        .purgeable_deployments(retention)
        .await
    }

    #[transactional(deployment, user, data_plane, organisation, quota, offer_override)]
    async fn purge_deployment(
        &self,
        id: &DeploymentId,
        retention: Duration,
    ) -> Result<bool, CoreError> {
        DeploymentServiceImpl::new(
            deployment_repository,
            user_repository,
            data_plane_repository,
            organisation_repository,
            LocalClusterProvisioner,
            self.placement_windows(),
            AuthariePolicy::new(permissions_in(&tx)),
            quota_repository,
            offer_override_repository,
        )
        .purge_deployment(id, retention)
        .await
    }

    #[transactional(deployment, user, data_plane, organisation, quota, offer_override)]
    async fn list_all_live_deployments(&self) -> Result<Vec<Deployment>, CoreError> {
        DeploymentServiceImpl::new(
            deployment_repository,
            user_repository,
            data_plane_repository,
            organisation_repository,
            LocalClusterProvisioner,
            self.placement_windows(),
            AuthariePolicy::new(permissions_in(&tx)),
            quota_repository,
            offer_override_repository,
        )
        .list_all_live_deployments()
        .await
    }

    #[transactional(
        deployment,
        user,
        data_plane,
        action,
        organisation,
        tier,
        subscription,
        billing_account,
        quota,
        offer_override
    )]
    async fn delete_deployment(
        &self,
        deployment_id: DeploymentId,
    ) -> Result<Deployment, CoreError> {
        let deployment = DeploymentServiceImpl::new(
            deployment_repository,
            user_repository,
            data_plane_repository,
            organisation_repository,
            LocalClusterProvisioner,
            self.placement_windows(),
            AuthariePolicy::new(permissions_in(&tx)),
            quota_repository,
            offer_override_repository,
        )
        .delete_deployment(deployment_id)
        .await?;
        announce_deletion(&deployment, action_repository).await?;

        let deleted_at = autharie_postgres::deployments::PostgresDeploymentRepository::new(&tx)
            .get_by_id(deployment.id)
            .await?
            .and_then(|stored| stored.deleted_at)
            .unwrap_or_else(chrono::Utc::now);

        SubscriptionLifecycle::new(
            tier_repository,
            subscription_repository,
            billing_account_repository,
            AuthariePolicy::new(permissions_in(&tx)),
        )
        .close_open(deployment.id, deleted_at)
        .await?;

        Ok(deployment)
    }

    #[transactional(
        deployment,
        user,
        data_plane,
        action,
        organisation,
        tier,
        subscription,
        billing_account,
        quota,
        offer_override
    )]
    async fn delete_deployment_for_organisation(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<Deployment, CoreError> {
        let deployment = DeploymentServiceImpl::new(
            deployment_repository,
            user_repository,
            data_plane_repository,
            organisation_repository,
            LocalClusterProvisioner,
            self.placement_windows(),
            AuthariePolicy::new(permissions_in(&tx)),
            quota_repository,
            offer_override_repository,
        )
        .delete_deployment_for_organisation(identity, organisation_id, deployment_id)
        .await?;
        announce_deletion(&deployment, action_repository).await?;

        let deleted_at = autharie_postgres::deployments::PostgresDeploymentRepository::new(&tx)
            .get_by_id(deployment.id)
            .await?
            .and_then(|stored| stored.deleted_at)
            .unwrap_or_else(chrono::Utc::now);

        SubscriptionLifecycle::new(
            tier_repository,
            subscription_repository,
            billing_account_repository,
            AuthariePolicy::new(permissions_in(&tx)),
        )
        .close_open(deployment.id, deleted_at)
        .await?;

        Ok(deployment)
    }

    #[transactional(deployment, user, data_plane, organisation, quota, offer_override)]
    async fn get_deployment(
        &self,
        deployment_id: DeploymentId,
    ) -> Result<Option<Deployment>, CoreError> {
        DeploymentServiceImpl::new(
            deployment_repository,
            user_repository,
            data_plane_repository,
            organisation_repository,
            LocalClusterProvisioner,
            self.placement_windows(),
            AuthariePolicy::new(permissions_in(&tx)),
            quota_repository,
            offer_override_repository,
        )
        .get_deployment(deployment_id)
        .await
    }

    #[transactional(deployment, user, data_plane, organisation, quota, offer_override)]
    async fn get_deployment_for_organisation(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<Deployment, CoreError> {
        DeploymentServiceImpl::new(
            deployment_repository,
            user_repository,
            data_plane_repository,
            organisation_repository,
            LocalClusterProvisioner,
            self.placement_windows(),
            AuthariePolicy::new(permissions_in(&tx)),
            quota_repository,
            offer_override_repository,
        )
        .get_deployment_for_organisation(identity, organisation_id, deployment_id)
        .await
    }

    #[transactional(deployment, user, data_plane, organisation, quota, offer_override)]
    async fn get_provisioning_for_organisation(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<Option<Provisioning>, CoreError> {
        DeploymentServiceImpl::new(
            deployment_repository,
            user_repository,
            data_plane_repository,
            organisation_repository,
            LocalClusterProvisioner,
            self.placement_windows(),
            AuthariePolicy::new(permissions_in(&tx)),
            quota_repository,
            offer_override_repository,
        )
        .get_provisioning_for_organisation(identity, organisation_id, deployment_id)
        .await
    }

    #[transactional(deployment, user, data_plane, organisation, quota, offer_override)]
    async fn list_deployments_by_organisation(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<Vec<Deployment>, CoreError> {
        DeploymentServiceImpl::new(
            deployment_repository,
            user_repository,
            data_plane_repository,
            organisation_repository,
            LocalClusterProvisioner,
            self.placement_windows(),
            AuthariePolicy::new(permissions_in(&tx)),
            quota_repository,
            offer_override_repository,
        )
        .list_deployments_by_organisation(identity, organisation_id)
        .await
    }

    #[transactional(deployment, user, data_plane, organisation, quota, offer_override)]
    async fn update_deployment(
        &self,
        deployment_id: DeploymentId,
        command: UpdateDeploymentCommand,
    ) -> Result<Deployment, CoreError> {
        let renames = command.name.is_some();
        let updated = DeploymentServiceImpl::new(
            deployment_repository,
            user_repository,
            data_plane_repository,
            organisation_repository,
            LocalClusterProvisioner,
            self.placement_windows(),
            AuthariePolicy::new(permissions_in(&tx)),
            quota_repository,
            offer_override_repository,
        )
        .update_deployment(deployment_id, command)
        .await?;
        if renames {
            self.refuse_platform_hostname(&updated)?;
        }

        Ok(updated)
    }

    #[transactional(deployment, user, data_plane, organisation, quota, offer_override)]
    async fn update_deployment_for_organisation(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        command: UpdateDeploymentCommand,
    ) -> Result<Deployment, CoreError> {
        let renames = command.name.is_some();
        let updated = DeploymentServiceImpl::new(
            deployment_repository,
            user_repository,
            data_plane_repository,
            organisation_repository,
            LocalClusterProvisioner,
            self.placement_windows(),
            AuthariePolicy::new(permissions_in(&tx)),
            quota_repository,
            offer_override_repository,
        )
        .update_deployment_for_organisation(identity, organisation_id, deployment_id, command)
        .await?;
        if renames {
            self.refuse_platform_hostname(&updated)?;
        }

        Ok(updated)
    }
}

/// Who the data plane is told asked: the row of the person, not the subject
/// their token carries, for the reason a backup records it that way -- an
/// action keeps it as a foreign key into `users`.
async fn asker<U: UserRepository>(
    users: &U,
    identity: &Identity,
) -> Result<ActionSource, CoreError> {
    match identity {
        Identity::User(user) => {
            let row = users
                .find_by_sub(&user.id)
                .await?
                .ok_or(CoreError::InvalidIdentity)?;

            Ok(ActionSource::User { user_id: row.id.0 })
        }
        Identity::Client(client) => Ok(ActionSource::Api {
            client_id: client.id.clone(),
        }),
        Identity::ApiToken(token) => Ok(ActionSource::Api {
            client_id: token.subject().to_string(),
        }),
    }
}

impl DeploymentPowerService for AutharieService {
    #[transactional(deployment, billing_suspension, backup_schedule, action, user)]
    async fn stop_deployment(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<Deployment, CoreError> {
        let source = asker(&user_repository, &identity).await?;
        let deployment = DeploymentPower::new(
            deployment_repository,
            billing_suspension_repository,
            autharie_postgres::action::PostgresActionRepository::new(&tx),
            AuthariePolicy::new(permissions_in(&tx)),
        )
        .stop(identity, organisation_id, deployment_id, chrono::Utc::now())
        .await?;

        Announcer::new(
            backup_schedule_repository,
            action_repository,
            self.archive_config(),
            self.deployment_domain(),
        )
        .announce_as(&deployment, STOP, source)
        .await?;

        Ok(deployment)
    }

    #[transactional(deployment, billing_suspension, backup_schedule, action, user)]
    async fn start_deployment(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<Deployment, CoreError> {
        let source = asker(&user_repository, &identity).await?;
        let deployment = DeploymentPower::new(
            deployment_repository,
            billing_suspension_repository,
            autharie_postgres::action::PostgresActionRepository::new(&tx),
            AuthariePolicy::new(permissions_in(&tx)),
        )
        .start(identity, organisation_id, deployment_id, chrono::Utc::now())
        .await?;

        Announcer::new(
            backup_schedule_repository,
            action_repository,
            self.archive_config(),
            self.deployment_domain(),
        )
        .announce_as(&deployment, START, source)
        .await?;

        Ok(deployment)
    }
}

#[cfg(test)]
mod tests {
    fn caller() -> Identity {
        Identity::User(autharie_auth::User {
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
    use crate::ArchiveConfig;
    use crate::dataplane::value_objects::Region;
    use crate::domain::deployments::{DeploymentKind, DeploymentName};
    use crate::domain::user::UserId;
    use sqlx::postgres::PgPoolOptions;
    use std::time::Duration;
    use uuid::Uuid;

    /// Genesis deserialises one `DeploymentPayloadV1` before it looks at the
    /// routing key, so every `deployment.*` action must carry the full set --
    /// including a delete, which needs none of it beyond the namespace.
    ///
    /// The field list is duplicated from `genesis-core`, deliberately and
    /// visibly: this crate does not depend on it, and a payload that fails to
    /// deserialise there costs a retry loop and a log dive rather than a
    /// compile error. Until the two share a type, this is the cheapest thing
    /// that fails on the right side.
    #[test]
    fn the_action_payload_carries_every_field_genesis_requires() {
        let deployment = sample_deployment();
        let payload = deployment_payload(&deployment, None, None);

        for field in [
            "deployment_id",
            "dataplane_id",
            "organisation_id",
            "name",
            "kind",
            "version",
            "namespace",
            "created_by",
        ] {
            assert!(
                payload.get(field).is_some_and(|v| !v.is_null()),
                "missing field `{field}` -- genesis rejects the whole payload"
            );
        }
    }

    #[test]
    fn the_action_payload_says_whether_the_deployment_is_stopped() {
        let mut deployment = sample_deployment();
        assert_eq!(
            deployment_payload(&deployment, None, None)["stopped"],
            json!(false)
        );

        deployment.status = DeploymentStatus::Stopped;
        assert_eq!(
            deployment_payload(&deployment, None, None)["stopped"],
            json!(true)
        );
    }

    /// The sizing travels too, so what placement reserved and what the operator
    /// deploys cannot disagree.
    #[test]
    fn the_action_payload_carries_the_resources_placement_reserved() {
        let deployment = sample_deployment();
        let payload = deployment_payload(&deployment, None, None);

        assert_eq!(payload["cpu_millis"], 500);
        assert_eq!(payload["memory_mib"], 1024);
        assert_eq!(payload["storage_gib"], 1);
    }

    /// @spec-free-1
    #[test]
    fn a_free_deployment_announces_a_shared_database_and_the_free_size() {
        use autharie_domain::{deployments::topology::Topology, offers::Offer};

        let mut deployment = sample_deployment();
        deployment.offer = Some(Offer::Free);
        deployment.resources = Offer::Free.resources();
        deployment.topology = Topology::SINGLE;
        let payload = deployment_payload(&deployment, None, None);

        assert_eq!(payload["database"], "shared");
        assert_eq!(payload["cpu_millis"], 100);
        assert_eq!(payload["memory_mib"], 256);
        assert_eq!(payload["storage_gib"], 1);
        assert_eq!(payload["replicas"], 1);
    }

    /// @spec-free-6
    #[test]
    fn a_paid_deployment_announces_a_database_of_its_own() {
        use autharie_domain::offers::Offer;

        for offer in Offer::ALL.into_iter().filter(|offer| *offer != Offer::Free) {
            let mut deployment = sample_deployment();
            deployment.offer = Some(offer);

            assert_eq!(
                deployment_payload(&deployment, None, None)["database"],
                "managed",
                "{offer}"
            );
        }
    }

    #[test]
    fn a_deployment_with_no_offer_announces_a_database_of_its_own() {
        let deployment = sample_deployment();

        assert_eq!(
            deployment_payload(&deployment, None, None)["database"],
            "managed"
        );
    }

    #[test]
    fn a_default_deployment_sends_one_replica_and_one_database_instance() {
        let payload = deployment_payload(&sample_deployment(), None, None);

        assert_eq!(payload["replicas"], 1);
        assert_eq!(payload["database_instances"], 1);
    }

    #[test]
    fn the_action_payload_carries_the_topology_of_the_deployment() {
        let mut deployment = sample_deployment();
        deployment.topology = crate::deployments::topology::Topology::new(3, 2).unwrap();
        let payload = deployment_payload(&deployment, None, None);

        assert_eq!(payload["replicas"], 3);
        assert_eq!(payload["database_instances"], 2);
    }

    /// The half of the chain that was missing: the operator has known how to
    /// archive since the CRDs landed, and nothing ever told it where to.
    #[test]
    fn the_action_payload_tells_the_data_plane_where_to_archive() {
        let deployment = sample_deployment();
        let destination = ArchiveConfig {
            bucket: Some(crate::backups::BucketName::new("autharie-backups").unwrap()),
            encryption: StoreEncryption::Managed,
        }
        .destination_for(deployment.organisation_id, deployment.id)
        .expect("a bucket is configured");
        let schedule = BackupSchedule::default_for(
            deployment.id,
            deployment.organisation_id,
            chrono::Utc::now(),
        );

        let payload = deployment_payload(
            &deployment,
            Some(archive_section(
                &destination,
                &StoreEncryption::Managed,
                &schedule,
            )),
            None,
        );

        assert_eq!(
            payload["archive"]["destination_path"],
            json!(format!(
                "s3://autharie-backups/{}/{}",
                deployment.organisation_id, deployment.id
            ))
        );
        assert_eq!(payload["archive"]["encryption"], json!("AES256"));
        assert_eq!(
            payload["archive"]["schedule"]["cron"],
            json!("0 30 2 * * *")
        );
        assert_eq!(payload["archive"]["schedule"]["zone"], json!("UTC"));
        assert_eq!(payload["archive"]["schedule"]["enabled"], json!(true));
    }

    #[test]
    fn a_customer_cloud_deployment_is_not_asked_to_archive_to_the_platform_store() {
        use autharie_domain::dataplane::{
            cloud_provider::{
                ControlPlaneKind, ControlPlaneOffer, ControlPlaneOfferId, Money, NodeType,
            },
            cluster_profile::{ClusterMode, ClusterProfile, Replication},
            credential::CloudCredentialId,
        };
        let config = ArchiveConfig {
            bucket: Some(crate::backups::BucketName::new("autharie-backups").unwrap()),
            encryption: StoreEncryption::Managed,
        };
        let shared = sample_deployment();
        let mut customer = sample_deployment();
        customer.distribution =
            autharie_domain::deployments::distribution::Distribution::CustomerCloud {
                credential_id: CloudCredentialId(uuid::Uuid::new_v4()),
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
            };

        assert!(archive_destination_for(&config, &shared).is_some());
        assert!(archive_destination_for(&config, &customer).is_none());
    }

    /// An installation that archives nowhere says so by absence. A deployment
    /// carrying an empty destination would produce a cluster that looks
    /// configured and fails every archive, hours later.
    #[test]
    fn a_deployment_with_nowhere_to_archive_carries_no_destination() {
        let deployment = sample_deployment();

        assert!(
            ArchiveConfig::default()
                .destination_for(deployment.organisation_id, deployment.id)
                .is_none()
        );
        assert!(
            deployment_payload(&deployment, None, None)
                .get("archive")
                .is_none()
        );
    }

    /// An installation with no domain configured says so by absence, the same
    /// way one with nowhere to archive does: Genesis keeps inventing
    /// `.autharie.local` rather than reading a hostname that was never decided.
    #[test]
    fn a_deployment_with_no_domain_configured_carries_no_hostname() {
        let deployment = sample_deployment();

        assert!(
            deployment_payload(&deployment, None, None)
                .get("hostname")
                .is_none()
        );
    }

    /// The hostname travels exactly as computed -- #281's record and this
    /// payload have to agree on it, or nothing resolves.
    #[test]
    fn the_action_payload_carries_the_hostname_it_was_given() {
        let deployment = sample_deployment();

        let payload =
            deployment_payload(&deployment, None, Some("auth.acme.autharie.fr".to_string()));

        assert_eq!(payload["hostname"], json!("auth.acme.autharie.fr"));
    }

    /// The cron stays local and the zone travels beside it. Converting once,
    /// here, would freeze whichever offset applied on the day the deployment
    /// was created, and daylight saving moves it twice a year afterwards.
    #[test]
    fn the_schedule_travels_in_its_own_zone() {
        let deployment = sample_deployment();
        let mut schedule = BackupSchedule::default_for(
            deployment.id,
            deployment.organisation_id,
            chrono::Utc::now(),
        );
        schedule.zone = "Europe/Paris".parse().expect("a real zone");

        let section = archive_section(
            &ArchiveConfig {
                bucket: Some(crate::backups::BucketName::new("autharie-backups").unwrap()),
                encryption: StoreEncryption::Managed,
            }
            .destination_for(deployment.organisation_id, deployment.id)
            .unwrap(),
            &StoreEncryption::Managed,
            &schedule,
        );

        assert_eq!(section["schedule"]["cron"], json!("0 30 2 * * *"));
        assert_eq!(section["schedule"]["zone"], json!("Europe/Paris"));
    }

    fn sample_deployment() -> Deployment {
        let at = chrono::Utc::now();
        Deployment {
            topology: Default::default(),
            id: DeploymentId(uuid::Uuid::new_v4()),
            organisation_id: OrganisationId(uuid::Uuid::new_v4()),
            dataplane_id: autharie_domain::dataplane::value_objects::DataPlaneId(
                uuid::Uuid::new_v4(),
            ),
            name: autharie_domain::deployments::DeploymentName("auth".to_string()),
            kind: autharie_domain::deployments::DeploymentKind::Ferriskey,
            version: autharie_domain::version::Version::new(26, 0, 1),
            status: autharie_domain::deployments::DeploymentStatus::Pending,
            namespace: "production-auth".to_string(),
            environment: autharie_domain::deployments::environment::Environment::Development,
            offer: None,
            restored_from: None,
            resources: autharie_domain::dataplane::value_objects::DeploymentResources::DEFAULT,
            created_by: autharie_domain::user::UserId(uuid::Uuid::new_v4()),
            created_at: at,
            updated_at: at,
            deployed_at: None,
            deleted_at: None,
            auto_upgrade: Default::default(),
            maintenance_window: None,
            network_access: autharie_domain::deployments::network::NetworkAccess::Open,
            last_verified_restore_at: None,
            last_restore_drill_seconds: None,
            log_shipping_enabled: false,
            failure_reason: None,
            iam_settings: Default::default(),
            distribution: Default::default(),
        }
    }

    fn service() -> AutharieService {
        let pool = PgPoolOptions::new()
            .acquire_timeout(Duration::from_millis(50))
            .connect_lazy("postgres://user:pass@127.0.0.1:1/db")
            .expect("valid database url");
        AutharieService::new(pool)
    }

    #[tokio::test]
    async fn create_deployment_maps_pool_error() {
        let command = CreateDeploymentCommand::new(
            OrganisationId(Uuid::new_v4()),
            DeploymentName("deployment".to_string()),
            DeploymentKind::Keycloak,
            autharie_domain::version::Version::new(1, 0, 0),
            UserId(Uuid::new_v4()),
            autharie_domain::deployments::environment::Environment::Production,
            Region::new("fr-par"),
            autharie_domain::offers::Offer::Standard,
        )
        .expect("a creatable name");

        let result = service().create_deployment(caller(), command).await;
        assert!(matches!(result, Err(CoreError::DatabaseError { .. })));
    }

    #[tokio::test]
    async fn list_deployments_maps_pool_error() {
        let result = service()
            .list_deployments_by_organisation(caller(), OrganisationId(Uuid::new_v4()))
            .await;

        assert!(matches!(result, Err(CoreError::DatabaseError { .. })));
    }

    #[tokio::test]
    async fn get_deployment_maps_pool_error() {
        let result = service().get_deployment(DeploymentId(Uuid::new_v4())).await;

        assert!(matches!(result, Err(CoreError::DatabaseError { .. })));
    }

    #[tokio::test]
    async fn get_deployment_for_organisation_maps_pool_error() {
        let result = service()
            .get_deployment_for_organisation(
                caller(),
                OrganisationId(Uuid::new_v4()),
                DeploymentId(Uuid::new_v4()),
            )
            .await;

        assert!(matches!(result, Err(CoreError::DatabaseError { .. })));
    }

    #[tokio::test]
    async fn delete_deployment_maps_pool_error() {
        let result = service()
            .delete_deployment(DeploymentId(Uuid::new_v4()))
            .await;

        assert!(matches!(result, Err(CoreError::DatabaseError { .. })));
    }

    #[tokio::test]
    async fn delete_deployment_for_organisation_maps_pool_error() {
        let result = service()
            .delete_deployment_for_organisation(
                caller(),
                OrganisationId(Uuid::new_v4()),
                DeploymentId(Uuid::new_v4()),
            )
            .await;

        assert!(matches!(result, Err(CoreError::DatabaseError { .. })));
    }

    #[tokio::test]
    async fn update_deployment_maps_pool_error() {
        let command = UpdateDeploymentCommand::new()
            .with_name(DeploymentName("name".to_string()))
            .expect("a publishable name");

        let result = service()
            .update_deployment(DeploymentId(Uuid::new_v4()), command)
            .await;

        assert!(matches!(result, Err(CoreError::DatabaseError { .. })));
    }

    #[tokio::test]
    async fn update_deployment_for_organisation_maps_pool_error() {
        let command = UpdateDeploymentCommand::new()
            .with_name(DeploymentName("name".to_string()))
            .expect("a publishable name");

        let result = service()
            .update_deployment_for_organisation(
                caller(),
                OrganisationId(Uuid::new_v4()),
                DeploymentId(Uuid::new_v4()),
                command,
            )
            .await;

        assert!(matches!(result, Err(CoreError::DatabaseError { .. })));
    }
}
