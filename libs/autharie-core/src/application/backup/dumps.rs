use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    action::{
        ActionPayload, ActionSource, ActionTarget, ActionType, ActionVersion, TargetKind,
        commands::RecordActionCommand, ports::ActionService, service::ActionServiceImpl,
    },
    audit::{
        AuditAction, AuditActor, AuditEntry, AuditEntryId, AuditTarget, AuditTargetKind,
        ports::AuditRepository,
    },
    backups::{
        BackupSchedule,
        dumps::{
            DUMP_RESTORE_DEADLINE, DUMP_RESTORE_OVERDUE_REASON, Dump, DumpName, DumpRestore,
            DumpRestoreRepository, DumpRestoreStatus, DumpStore, dump_key,
        },
        ports::BackupPolicy,
    },
    dataplane::{herald_identity::speaking_for, value_objects::DataPlaneId},
    deployments::{Deployment, DeploymentId, DeploymentStatus, ports::DeploymentRepository},
    generate_uuid_v7,
    offers::DatabasePlacement,
    organisation::OrganisationId,
    platform::{PlatformRight, ports::PlatformPolicy},
    user::ports::UserRepository,
};
use autharie_macros::transactional;
use chrono::Utc;
use uuid::Uuid;

use crate::{
    AutharieService,
    application::deployment::{archive_section, deployment_payload},
    infrastructure::role::permissions_in,
    policy::{AuthariePolicy, PlatformRightsPolicy},
};

const RESTORE_REQUESTED: &str = "deployment.dump.restore_requested";
const RESTORED: &str = "deployment.dump.restored";
const RESTORE_FAILED: &str = "deployment.dump.restore_failed";

fn is_on_shared_database(deployment: &Deployment) -> bool {
    deployment
        .offer
        .is_some_and(|offer| offer.database() == DatabasePlacement::Shared)
}

async fn deployment_in(
    deployments: &impl DeploymentRepository,
    organisation_id: OrganisationId,
    deployment_id: DeploymentId,
) -> Result<Deployment, CoreError> {
    deployments
        .get_by_id(deployment_id)
        .await?
        .filter(|deployment| deployment.organisation_id == organisation_id)
        .ok_or(CoreError::DeploymentNotFound {
            id: deployment_id.0,
        })
}

fn audit_entry(
    deployment: &Deployment,
    actor: AuditActor,
    action: &str,
    at: chrono::DateTime<Utc>,
) -> AuditEntry {
    AuditEntry::record(
        AuditEntryId(generate_uuid_v7()),
        deployment.organisation_id,
        actor,
        AuditAction(action.to_string()),
        AuditTarget {
            kind: AuditTargetKind::Deployment,
            id: deployment.id.0,
        },
        None,
        at,
    )
}

impl AutharieService {
    pub async fn list_dumps<S: DumpStore>(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        store: Option<&S>,
    ) -> Result<(Vec<Dump>, Option<DumpRestore>), CoreError> {
        let deployment = self
            .open_dump_listing(identity, organisation_id, deployment_id)
            .await?;

        let dumps = match store {
            Some(store) if is_on_shared_database(&deployment) => {
                store.list_dumps(&deployment.id).await?
            }
            _ => Vec::new(),
        };

        let restore = self.latest_dump_restore(deployment.id).await?;

        Ok((dumps, restore))
    }

    pub async fn restore_dump<S: DumpStore>(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
        dump: DumpName,
        store: Option<&S>,
    ) -> Result<DumpRestore, CoreError> {
        let deployment = self
            .check_dump_restore(identity.clone(), organisation_id, deployment_id)
            .await?;

        let store = store.ok_or(CoreError::NoArchiveBucket)?;

        let present = store
            .list_dumps(&deployment.id)
            .await?
            .iter()
            .any(|listed| listed.name == dump);
        if !present {
            return Err(CoreError::DumpNotFound {
                deployment: deployment.id.0,
                name: dump.to_string(),
            });
        }

        self.record_dump_restore(identity, deployment, dump).await
    }

    #[transactional(deployment, dump_restore)]
    async fn open_dump_listing(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<Deployment, CoreError> {
        AuthariePolicy::new(permissions_in(&tx))
            .can_view_backups(identity, organisation_id)
            .await?;

        let deployment =
            deployment_in(&deployment_repository, organisation_id, deployment_id).await?;

        dump_restore_repository
            .fail_overdue(
                Utc::now() - DUMP_RESTORE_DEADLINE,
                DUMP_RESTORE_OVERDUE_REASON,
            )
            .await?;

        Ok(deployment)
    }

    #[transactional(dump_restore)]
    async fn latest_dump_restore(
        &self,
        deployment_id: DeploymentId,
    ) -> Result<Option<DumpRestore>, CoreError> {
        dump_restore_repository.latest(&deployment_id).await
    }

    #[transactional(deployment, dump_restore)]
    async fn check_dump_restore(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<Deployment, CoreError> {
        let platform = PlatformRightsPolicy::new();
        if platform
            .require(identity.clone(), PlatformRight::ActOnTenant)
            .await
            .is_err()
        {
            AuthariePolicy::new(permissions_in(&tx))
                .can_manage_backups(identity, organisation_id)
                .await?;
        }

        let deployment =
            deployment_in(&deployment_repository, organisation_id, deployment_id).await?;

        if !is_on_shared_database(&deployment) {
            return Err(CoreError::DeploymentNotOnSharedDatabase {
                deployment: deployment.id.0,
            });
        }

        if deployment.status != DeploymentStatus::Successful {
            return Err(CoreError::DeploymentNotRunning {
                deployment: deployment.id.0,
                status: deployment.status.to_string(),
            });
        }

        dump_restore_repository
            .fail_overdue(
                Utc::now() - DUMP_RESTORE_DEADLINE,
                DUMP_RESTORE_OVERDUE_REASON,
            )
            .await?;

        if dump_restore_repository
            .latest(&deployment.id)
            .await?
            .is_some_and(|restore| restore.status == DumpRestoreStatus::Requested)
        {
            return Err(CoreError::DumpRestoreInFlight {
                deployment: deployment.id.0,
            });
        }

        Ok(deployment)
    }

    #[transactional(dump_restore, audit, action, user)]
    async fn record_dump_restore(
        &self,
        identity: Identity,
        deployment: Deployment,
        dump: DumpName,
    ) -> Result<DumpRestore, CoreError> {
        let requested_at = Utc::now();

        let destination = self
            .archive_config()
            .destination_for(deployment.organisation_id, deployment.id)
            .ok_or(CoreError::NoArchiveBucket)?;

        let asker = user_repository
            .find_by_sub(identity.id())
            .await?
            .ok_or(CoreError::InvalidIdentity)?
            .id;

        let restore = dump_restore_repository
            .request(
                generate_uuid_v7(),
                &deployment.id,
                &dump,
                Some(asker.0),
                requested_at,
            )
            .await?;

        let schedule =
            BackupSchedule::default_for(deployment.id, deployment.organisation_id, requested_at);
        let archive = archive_section(&destination, self.archive_encryption(), &schedule);

        let mut payload = deployment_payload(&deployment, Some(archive), None);
        payload["dump_restore"] = serde_json::json!({
            "id": restore.id,
            "key": dump_key(&deployment.id, &dump),
            "requested_at": restore.requested_at,
        });

        ActionServiceImpl::new(action_repository)
            .record_action(RecordActionCommand::new(
                deployment.id,
                deployment.dataplane_id,
                ActionType("deployment.restore_dump".to_string()),
                ActionTarget {
                    kind: TargetKind::Deployment,
                    id: deployment.id.0,
                },
                ActionPayload { data: payload },
                ActionVersion(1),
                ActionSource::User { user_id: asker.0 },
            ))
            .await?;

        audit_repository
            .append(audit_entry(
                &deployment,
                AuditActor::User {
                    user_id: asker.0,
                    agent: None,
                },
                RESTORE_REQUESTED,
                requested_at,
            ))
            .await?;

        Ok(restore)
    }

    #[transactional(deployment, data_plane, dump_restore, audit)]
    pub async fn record_dump_restore_outcome(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
        deployment_id: DeploymentId,
        restore_id: Uuid,
        succeeded: bool,
        reason: Option<String>,
    ) -> Result<(), CoreError> {
        let speaking = speaking_for(&data_plane_repository, &identity).await?;
        speaking.is(dataplane_id)?;

        let deployment = deployment_repository
            .get_by_id(deployment_id)
            .await?
            .ok_or(CoreError::DeploymentNotFound {
                id: deployment_id.0,
            })?;

        if deployment.dataplane_id != speaking.dataplane() {
            return Err(CoreError::PermissionDenied {
                reason: "this deployment does not run on that data plane".to_string(),
            });
        }

        let settled_at = Utc::now();
        let (status, action) = if succeeded {
            (DumpRestoreStatus::Succeeded, RESTORED)
        } else {
            (DumpRestoreStatus::Failed, RESTORE_FAILED)
        };

        let settled = dump_restore_repository
            .settle(
                restore_id,
                &deployment.id,
                status,
                reason.as_deref().filter(|_| !succeeded),
                settled_at,
            )
            .await?;

        if settled.is_some() {
            audit_repository
                .append(audit_entry(
                    &deployment,
                    AuditActor::System,
                    action,
                    settled_at,
                ))
                .await?;
        }

        Ok(())
    }
}
