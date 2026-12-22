mod dumps;

use autharie_auth::Identity;
use autharie_domain::dataplane::herald_identity::speaking_for;
use autharie_domain::{
    CoreError,
    action::{
        ActionPayload, ActionSource, ActionTarget, ActionType, ActionVersion, TargetKind,
        commands::RecordActionCommand,
        ports::{ActionRepository, ActionService},
        service::ActionServiceImpl,
    },
    backups::{
        ArchivePrefix, Backup, BackupId, BackupSchedule,
        archive_sweep::RetentionVerdict,
        commands::{
            AskForBackupCommand, RecordArchiveCommand, RecordArchiveFailureCommand,
            RecordDrillOutcomeCommand, SetBackupScheduleCommand,
        },
        drill_schedule::{self, DrillTrigger},
        plan_restore,
        ports::{BackupRepository, BackupScheduleRepository, BackupService},
        restore::{PlannedRestore, RestoreBackupCommand},
        schedule::refuse_if_one_is_already_coming,
        service::BackupServiceImpl,
    },
    billing::lifecycle::{Restorer, SubscriptionLifecycle},
    dataplane::ports::DataPlaneRepository,
    deployments::{
        Deployment, DeploymentId,
        commands::{CreateDeploymentCommand, Recovery},
        cutover::{CutoverCommand, plan_cutover},
        ports::DeploymentRepository,
        service::DeploymentServiceImpl,
    },
    organisation::OrganisationId,
    platform::{PlatformRight, ports::PlatformPolicy},
    user::ports::UserRepository,
};
use autharie_macros::transactional;

use crate::{
    AutharieService,
    application::deployment::{archive_section, deployment_hostname, deployment_payload},
    infrastructure::role::permissions_in,
    policy::{AuthariePolicy, PlatformRightsPolicy},
};

/// What the data plane is told to bootstrap the recovery from.
///
/// Beside the ordinary deployment payload rather than folded into it: a data
/// plane that ignores this section provisions an empty instance, which is the
/// old behaviour and not a silent half-restore of somebody's data.
fn restore_section(planned: &PlannedRestore, backup: &Backup) -> serde_json::Value {
    serde_json::json!({
        "backup_id": backup.id.0,
        "destination_path": planned.source.destination_path,
        // Barman files an archive under the cluster that wrote it. A recovery
        // pointed at the prefix but not the server finds nothing and comes up
        // empty, which looks exactly like a restore that worked.
        "server_name": planned.source.server_name,
        "postgres_major": planned.target.postgres_major.0,
    })
}

/// What a `deployment.drill` action carries (#185).
///
/// Sized and sourced exactly like a restore -- `plan_restore` decides both --
/// but addressed to the deployment being drilled rather than to a new one:
/// there is no recovery deployment here, only a throwaway instance genesis
/// builds, measures and removes on its own.
fn drill_payload(
    deployment: &Deployment,
    planned: &PlannedRestore,
    backup: &Backup,
) -> serde_json::Value {
    serde_json::json!({
        "deployment_id": deployment.id.0,
        "organisation_id": deployment.organisation_id.0,
        "kind": deployment.kind.to_string(),
        "version": deployment.version.to_string(),
        "cpu_millis": planned.resources.cpu_millis,
        "memory_mib": planned.resources.memory_mib,
        "storage_gib": planned.resources.storage_gib,
        "source": {
            "destination_path": planned.source.destination_path,
            "server_name": planned.source.server_name,
            "backup_id": backup.id.0,
        },
    })
}

impl AutharieService {
    #[transactional(backup)]
    pub async fn deployments_with_archives(&self) -> Result<Vec<DeploymentId>, CoreError> {
        backup_repository.deployments_with_archives().await
    }

    #[transactional(backup, backup_schedule)]
    pub async fn retention_verdict(
        &self,
        deployment: &DeploymentId,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<Option<(ArchivePrefix, RetentionVerdict)>, CoreError> {
        let backups = backup_repository.list_for_deployment(deployment).await?;
        let Some(first) = backups.first() else {
            return Ok(None);
        };

        let organisation = first.organisation_id;
        let retention = match backup_schedule_repository.get(deployment).await? {
            Some(schedule) => schedule.retention,
            None => BackupSchedule::default_for(*deployment, organisation, now).retention,
        };

        Ok(RetentionVerdict::of(&retention, &backups, now)
            .map(|verdict| (ArchivePrefix::new(organisation, *deployment), verdict)))
    }

    #[transactional(backup)]
    pub async fn forget_archives(&self, ids: &[BackupId]) -> Result<(), CoreError> {
        for id in ids {
            backup_repository.forget(id).await?;
        }

        Ok(())
    }
}

impl BackupService for AutharieService {
    /// One transaction for the lookup and the write. Two reports of the same
    /// archive arriving together would otherwise both find nothing and both
    /// insert; the unique index would catch the second, but as a database
    /// error rather than as the no-op a redelivery is.
    #[transactional(backup, backup_schedule, deployment, audit, data_plane)]
    async fn record_archive(
        &self,
        identity: Identity,
        command: RecordArchiveCommand,
    ) -> Result<Backup, CoreError> {
        // Which data plane is reporting, read from its credential. It used to
        // be whatever the report said.
        let speaking = speaking_for(&data_plane_repository, &identity).await?;

        BackupServiceImpl::new(
            backup_repository,
            backup_schedule_repository,
            deployment_repository,
            audit_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            PlatformRightsPolicy::new(),
        )
        .record_archive(speaking, command)
        .await
    }

    #[transactional(backup, backup_schedule, deployment, audit, data_plane)]
    async fn record_archive_failure(
        &self,
        identity: Identity,
        command: RecordArchiveFailureCommand,
    ) -> Result<(), CoreError> {
        let speaking = speaking_for(&data_plane_repository, &identity).await?;

        BackupServiceImpl::new(
            backup_repository,
            backup_schedule_repository,
            deployment_repository,
            audit_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            PlatformRightsPolicy::new(),
        )
        .record_archive_failure(speaking, command)
        .await
    }

    #[transactional(backup, backup_schedule, deployment, audit)]
    async fn list_backups(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<Vec<Backup>, CoreError> {
        BackupServiceImpl::new(
            backup_repository,
            backup_schedule_repository,
            deployment_repository,
            audit_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            PlatformRightsPolicy::new(),
        )
        .list_backups(identity, organisation_id, deployment_id)
        .await
    }

    #[transactional(backup, backup_schedule, deployment, audit)]
    async fn get_backup_schedule(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<BackupSchedule, CoreError> {
        BackupServiceImpl::new(
            backup_repository,
            backup_schedule_repository,
            deployment_repository,
            audit_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            PlatformRightsPolicy::new(),
        )
        .get_backup_schedule(identity, organisation_id, deployment_id)
        .await
    }

    #[transactional(backup, backup_schedule, deployment, audit, action)]
    async fn set_backup_schedule(
        &self,
        identity: Identity,
        command: SetBackupScheduleCommand,
    ) -> Result<BackupSchedule, CoreError> {
        let deployment_id = command.deployment_id;

        let schedule = BackupServiceImpl::new(
            backup_repository,
            backup_schedule_repository,
            autharie_postgres::deployments::PostgresDeploymentRepository::new(&tx),
            audit_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            PlatformRightsPolicy::new(),
        )
        .set_backup_schedule(identity, command)
        .await?;

        // A schedule the data plane never hears about is a row, not a
        // schedule. Recorded in the same transaction as the write it
        // describes, for the reason every other action is: one that outlives a
        // rolled-back change would have the cluster archiving on terms the
        // control plane does not believe it set.
        let deployment = deployment_repository
            .get_by_id(deployment_id)
            .await?
            .ok_or(CoreError::DeploymentNotFound {
                id: deployment_id.0,
            })?;

        let archive = self
            .archive_config()
            .destination_for(deployment.organisation_id, deployment.id)
            .map(|destination| archive_section(&destination, self.archive_encryption(), &schedule));

        // An installation that archives nowhere has nothing to tell the data
        // plane. The row stands, so turning archiving on later applies what
        // the customer already chose.
        if archive.is_some() {
            // Genesis applies this payload's whole desired state, hostname
            // included -- an update that left it out would revert an
            // instance's real hostname back to Genesis's own fallback the
            // moment anybody turned archiving on.
            let hostname = deployment_hostname(self.deployment_domain(), &deployment);

            ActionServiceImpl::new(action_repository)
                .record_action(RecordActionCommand::new(
                    deployment.id,
                    deployment.dataplane_id,
                    ActionType("deployment.update".to_string()),
                    ActionTarget {
                        kind: TargetKind::Deployment,
                        id: deployment.id.0,
                    },
                    ActionPayload {
                        data: deployment_payload(&deployment, archive, hostname),
                    },
                    ActionVersion(1),
                    ActionSource::System,
                ))
                .await?;
        }

        Ok(schedule)
    }

    /// One transaction for the check and the action, because the check is
    /// about what has already been recorded: two requests landing together
    /// would each find no other and both record one.
    #[transactional(backup, backup_schedule, audit, action, user)]
    async fn ask_for_backup(
        &self,
        identity: Identity,
        command: AskForBackupCommand,
    ) -> Result<(), CoreError> {
        let asked_at = chrono::Utc::now();
        let deployment_id = command.deployment_id;
        let requested_by = command.requested_by;

        let deployment = BackupServiceImpl::new(
            autharie_postgres::backups::PostgresBackupRepository::new(&tx),
            backup_schedule_repository,
            autharie_postgres::deployments::PostgresDeploymentRepository::new(&tx),
            audit_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            PlatformRightsPolicy::new(),
        )
        .ask_for_backup(identity, command)
        .await?;

        // An installation that archives nowhere cannot take a backup, and an
        // action asking for one is work that cannot succeed. Refused here,
        // where somebody reads the answer, rather than on a data plane that
        // would report a failure nobody asked about.
        let destination = self
            .archive_config()
            .destination_for(deployment.organisation_id, deployment.id)
            .ok_or_else(|| {
                CoreError::InternalError("this installation has nowhere to archive to".to_string())
            })?;

        // The row's own id, not the subject the token carries. An action
        // records who asked as a foreign key into `users`, and a subject
        // written straight into that column is refused by the database --
        // which is how this was found, as an opaque 400 with nothing in the
        // logs.
        let asker = user_repository
            .find_by_sub(&requested_by.to_string())
            .await?
            .ok_or(CoreError::InvalidIdentity)?
            .id;

        let asked_for = ActionType("deployment.backup".to_string());

        refuse_if_one_is_already_coming(
            asked_at,
            action_repository
                .last_of_type(deployment_id, &asked_for)
                .await?,
            // Newest first, so the first row is the most recent archive this
            // deployment actually has.
            backup_repository
                .list_for_deployment(&deployment_id)
                .await?
                .first()
                // When it finished, not when it started: a request answered
                // by an archive that began before it is not answered at all.
                .map(|archive| archive.finished_at),
        )?;

        // The schedule travels with it, unchanged. The data plane is told
        // where to write and on what terms in one payload, so a one-off
        // archive cannot land somewhere the scheduled ones do not.
        let schedule =
            BackupSchedule::default_for(deployment.id, deployment.organisation_id, asked_at);
        let archive = archive_section(&destination, self.archive_encryption(), &schedule);

        ActionServiceImpl::new(action_repository)
            .record_action(RecordActionCommand::new(
                deployment.id,
                deployment.dataplane_id,
                asked_for,
                ActionTarget {
                    kind: TargetKind::Deployment,
                    id: deployment.id.0,
                },
                ActionPayload {
                    // deployment.backup never reaches Genesis's
                    // DesiredIdentityInstance::from_payload -- it only
                    // creates an IdentityInstanceBackup -- so there is
                    // nothing here for a hostname to protect.
                    data: deployment_payload(&deployment, Some(archive), None),
                },
                ActionVersion(1),
                ActionSource::User { user_id: asker.0 },
            ))
            .await?;

        Ok(())
    }

    /// Reading an archive, placing a second deployment, and telling the data
    /// plane where to read from -- in one transaction.
    ///
    /// One transaction because the three are one act. A recovery inserted
    /// without its action is an empty instance nobody asked for; an action
    /// recorded without its row is a data plane bootstrapping a deployment the
    /// control plane does not know about.
    #[transactional(
        backup,
        backup_schedule,
        deployment,
        audit,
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
    async fn restore_backup(
        &self,
        identity: Identity,
        command: RestoreBackupCommand,
    ) -> Result<Deployment, CoreError> {
        let (archive, source) = BackupServiceImpl::new(
            backup_repository,
            autharie_postgres::backups::PostgresBackupScheduleRepository::new(&tx),
            autharie_postgres::deployments::PostgresDeploymentRepository::new(&tx),
            audit_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            PlatformRightsPolicy::new(),
        )
        .restorable(identity.clone(), command.organisation_id, command.backup)
        .await?;

        if source.past_retention(self.deleted_retention(), chrono::Utc::now()) {
            return Err(CoreError::BackupNotFound {
                id: command.backup.0,
            });
        }

        // Only to answer what a source that predates the catalogue is placed
        // as. The tenancy it already runs under is the one thing a recovery
        // must not change.
        let source_mode = data_plane_repository
            .find_by_id(&source.dataplane_id)
            .await?
            .ok_or(CoreError::DataPlaneNotFound {
                id: source.dataplane_id,
            })?
            .allocation
            .mode();

        let bucket = self.archive_config().bucket.clone().ok_or_else(|| {
            // Not a not-found: the archive is recorded, this installation just
            // has nowhere to read it from, which is a deployment question and
            // not something the caller can fix by asking differently.
            CoreError::InternalError(
                "this installation has no archive bucket configured".to_string(),
            )
        })?;

        let planned = plan_restore(&archive, &source, source_mode, bucket.as_str())?;

        let restorer = if PlatformRightsPolicy::new()
            .require(identity.clone(), PlatformRight::ActOnTenant)
            .await
            .is_ok()
        {
            Restorer::Staff
        } else {
            Restorer::Member(identity.clone())
        };

        let lifecycle = SubscriptionLifecycle::new(
            tier_repository,
            subscription_repository,
            billing_account_repository,
            AuthariePolicy::new(permissions_in(&tx)),
        );

        let terms = lifecycle
            .restore_terms(&restorer, source.id, command.organisation_id, planned.offer)
            .await?;

        let recovery = DeploymentServiceImpl::new(
            deployment_repository,
            user_repository,
            autharie_postgres::dataplane::PostgresDataPlaneRepository::new(&tx),
            organisation_repository,
            self.placement_windows(),
            AuthariePolicy::new(permissions_in(&tx)),
            quota_repository,
            offer_override_repository,
        )
        .with_platform_builds(self.platform_builds())
        // Placed, not created: whether this caller may restore was settled
        // above, against the right an operator holds or the one a member holds
        // on their own organisation. Going through `create_deployment` would
        // ask a third question -- is this caller a member of that organisation
        // -- which an operator restoring somebody else's deployment is not,
        // and never will be.
        .place(
            CreateDeploymentCommand::new(
                command.organisation_id,
                command.name,
                planned.target.release.kind.clone(),
                planned.target.release.version.clone(),
                command.requested_by,
                // Both inherited. A restore is not the moment to change
                // product, size or environment: coming back as something else
                // is a migration, and a migration is a restore plus a decision.
                source.environment,
                command.region,
                planned.offer,
            )?
            .recovering(Recovery {
                backup: archive.id,
                resources: planned.resources,
                topology: source.topology,
            })
            .pin_region(),
        )
        .await?;

        lifecycle
            .open(&recovery, terms, recovery.created_at)
            .await?;

        // The recovery archives on the platform's default terms from the
        // moment it exists, for the reason a created deployment does: the
        // alternative is an instance holding restored production data and
        // backed up by nothing.
        let archive_directive = match self
            .archive_config()
            .destination_for(recovery.organisation_id, recovery.id)
        {
            None => None,
            Some(destination) => {
                let schedule = BackupSchedule::default_for(
                    recovery.id,
                    recovery.organisation_id,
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

        // The row's own id, not the subject the token carries. An action
        // records who asked as a foreign key into `users`, and this path wrote
        // the subject straight into it -- the same mistake the ask path made,
        // and invisible here until something consumed the action.
        let asker = autharie_postgres::user::PostgresUserRepository::new(&tx)
            .find_by_sub(&command.requested_by.to_string())
            .await?
            .ok_or(CoreError::InvalidIdentity)?
            .id;

        // A restore is a creation with a source, and gets its own hostname
        // the same way: Genesis applies it through the same Apply path
        // `deployment.create` does, and an instance recovered onto a new
        // deployment still needs somewhere real to resolve to.
        //
        let hostname = deployment_hostname(self.deployment_domain(), &recovery);

        let mut payload = deployment_payload(&recovery, archive_directive, hostname);
        payload["restore"] = restore_section(&planned, &archive);

        ActionServiceImpl::new(action_repository)
            .record_action(RecordActionCommand::new(
                recovery.id,
                recovery.dataplane_id,
                // Its own type, not `deployment.create`. A data plane that
                // treats the two alike would provision an empty instance and
                // report it running, and the difference between that and a
                // restore is the whole point.
                ActionType("deployment.restore".to_string()),
                ActionTarget {
                    kind: TargetKind::Deployment,
                    id: recovery.id.0,
                },
                ActionPayload { data: payload },
                ActionVersion(1),
                ActionSource::User { user_id: asker.0 },
            ))
            .await?;

        Ok(recovery)
    }

    /// Moves a hostname from one deployment to the other.
    ///
    /// One transaction for the whole swap, for the reason `restore_backup`
    /// is: a name change recorded without the actions that repropagate it is
    /// a control plane that thinks the swap happened and a Gateway that
    /// never heard about it.
    #[transactional(backup, deployment, audit, action)]
    async fn cutover(
        &self,
        identity: Identity,
        command: CutoverCommand,
    ) -> Result<(Deployment, Deployment), CoreError> {
        let (promote, demote) = BackupServiceImpl::new(
            backup_repository,
            autharie_postgres::backups::PostgresBackupScheduleRepository::new(&tx),
            autharie_postgres::deployments::PostgresDeploymentRepository::new(&tx),
            audit_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            PlatformRightsPolicy::new(),
        )
        .cutover_pair(identity, command)
        .await?;

        let plan = plan_cutover(&promote, &demote)?;

        // Three writes, not two: a direct swap can transiently give both
        // rows the same name inside this transaction, and the repository's
        // own constraint proving two live deployments never hold one
        // hostname is not deferrable. The parking name never collides with
        // anything real, so it never trips.
        let mut parked = promote.clone();
        parked.name = plan.parking_name;
        parked.updated_at = chrono::Utc::now();
        deployment_repository.update(parked).await?;

        let mut demote = demote;
        demote.name = plan.demote_new_name;
        demote.updated_at = chrono::Utc::now();
        deployment_repository.update(demote.clone()).await?;

        let mut promote = promote;
        promote.name = plan.promote_new_name;
        promote.updated_at = chrono::Utc::now();
        deployment_repository.update(promote.clone()).await?;

        // The row's own id, not the subject the token carries -- the same
        // resolution `restore_backup` does, for the same reason.
        let asker = autharie_postgres::user::PostgresUserRepository::new(&tx)
            .find_by_sub(&command.requested_by.to_string())
            .await?
            .ok_or(CoreError::InvalidIdentity)?
            .id;

        // Renaming changes nothing served on its own: Genesis re-applies an
        // `IdentityInstance` only when a `deployment.update` action tells it
        // to, and that is what has the operator repoint each HTTPRoute.
        // Archive is deliberately absent from both payloads -- Genesis skips
        // the schedule resource entirely when it is, leaving whatever each
        // deployment's own already stands rather than touching it over a
        // change that has nothing to do with backups.
        let actions = ActionServiceImpl::new(action_repository);

        for deployment in [&promote, &demote] {
            let hostname = deployment_hostname(self.deployment_domain(), deployment);

            actions
                .record_action(RecordActionCommand::new(
                    deployment.id,
                    deployment.dataplane_id,
                    ActionType("deployment.update".to_string()),
                    ActionTarget {
                        kind: TargetKind::Deployment,
                        id: deployment.id.0,
                    },
                    ActionPayload {
                        data: deployment_payload(deployment, None, hostname),
                    },
                    ActionVersion(1),
                    ActionSource::User { user_id: asker.0 },
                ))
                .await?;
        }

        Ok((promote, demote))
    }

    /// Every deployment a drill (#185) may run against right now.
    #[transactional(backup_schedule, deployment)]
    async fn deployments_due_for_drill(&self) -> Result<Vec<DeploymentId>, CoreError> {
        let now = chrono::Utc::now();
        let mut due = Vec::new();

        for schedule in backup_schedule_repository.list_enabled().await? {
            let Some(deployment) = deployment_repository
                .get_by_id(schedule.deployment_id)
                .await?
            else {
                // Gone since the schedule was read -- nothing to drill.
                continue;
            };

            if drill_schedule::consider(now, &deployment).is_ok() {
                due.push(deployment.id);
            }
        }

        Ok(due)
    }

    /// Asks the deployment's own data plane to drill its latest archive.
    ///
    /// The sizing and the source are `plan_restore`'s exactly -- the same
    /// logic a real restore uses -- but nothing here creates a `Deployment`
    /// row: genesis builds the throwaway instance, measures it, and removes
    /// it on its own, and this only has to hand it what to restore.
    #[transactional(backup, backup_schedule, deployment, data_plane, action)]
    async fn trigger_drill(&self, deployment_id: DeploymentId) -> Result<DrillTrigger, CoreError> {
        let deployment = deployment_repository
            .get_by_id(deployment_id)
            .await?
            .ok_or(CoreError::DeploymentNotFound {
                id: deployment_id.0,
            })?;

        let now = chrono::Utc::now();
        let claimed = backup_schedule_repository
            .claim_drill(&deployment.id, now, now - drill_schedule::DRILL_RETRY_AFTER)
            .await?;
        if !claimed {
            return Ok(DrillTrigger::AttemptedRecently);
        }

        // Newest first: the drill proves the restore path this deployment
        // would actually be brought back from today, not an arbitrary past
        // one.
        let latest = backup_repository
            .list_for_deployment(&deployment.id)
            .await?
            .into_iter()
            .next()
            .ok_or(CoreError::NoBackupToVerify {
                deployment: deployment.id.0,
            })?;

        let source_mode = data_plane_repository
            .find_by_id(&deployment.dataplane_id)
            .await?
            .ok_or(CoreError::DataPlaneNotFound {
                id: deployment.dataplane_id,
            })?
            .allocation
            .mode();

        let bucket = self.archive_config().bucket.clone().ok_or_else(|| {
            CoreError::InternalError(
                "this installation has no archive bucket configured".to_string(),
            )
        })?;

        let planned = plan_restore(&latest, &deployment, source_mode, bucket.as_str())?;

        ActionServiceImpl::new(action_repository)
            .record_action(RecordActionCommand::new(
                deployment.id,
                deployment.dataplane_id,
                ActionType("deployment.drill".to_string()),
                ActionTarget {
                    kind: TargetKind::Deployment,
                    id: deployment.id.0,
                },
                ActionPayload {
                    data: drill_payload(&deployment, &planned, &latest),
                },
                ActionVersion(1),
                // Fired by the scheduler on the deployment's own maintenance
                // window, not by anybody asking.
                ActionSource::System,
            ))
            .await?;

        Ok(DrillTrigger::Queued)
    }

    /// Records what a drill (#185) proved, or did not.
    #[transactional(backup, deployment, data_plane, audit)]
    async fn record_drill_outcome(
        &self,
        identity: Identity,
        command: RecordDrillOutcomeCommand,
    ) -> Result<(), CoreError> {
        let speaking = speaking_for(&data_plane_repository, &identity).await?;

        BackupServiceImpl::new(
            backup_repository,
            autharie_postgres::backups::PostgresBackupScheduleRepository::new(&tx),
            deployment_repository,
            audit_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            PlatformRightsPolicy::new(),
        )
        .record_drill_outcome(speaking, command)
        .await
    }

    #[transactional(backup, deployment)]
    async fn find_backup_signals(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<autharie_domain::backups::ports::BackupSignalUpdate>, CoreError> {
        BackupServiceImpl::new(
            backup_repository,
            autharie_postgres::backups::PostgresBackupScheduleRepository::new(&tx),
            deployment_repository,
            autharie_postgres::audit::PostgresAuditRepository::new(&tx),
            AuthariePolicy::new(permissions_in(&tx)),
            PlatformRightsPolicy::new(),
        )
        .find_backup_signals(now)
        .await
    }

    #[transactional(backup, backup_schedule, deployment, audit)]
    async fn find_drill_signals(
        &self,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<autharie_domain::backups::ports::BackupSignalUpdate>, CoreError> {
        BackupServiceImpl::new(
            backup_repository,
            backup_schedule_repository,
            deployment_repository,
            audit_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            PlatformRightsPolicy::new(),
        )
        .find_drill_signals(now)
        .await
    }
}
