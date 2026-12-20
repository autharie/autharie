use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    action::TargetKind,
    action::{
        ActionPayload, ActionSource, ActionTarget, ActionType, ActionVersion,
        commands::RecordActionCommand, ports::ActionService, service::ActionServiceImpl,
    },
    audit::{
        AuditActor, AuditTarget, AuditTargetKind,
        commands::RecordAuditEntryCommand,
        ports::AuditService,
        service::{AuditServiceImpl, audit_actor},
    },
    deployments::Deployment,
    upgrades::{
        commands::{RequestUpgradeCommand, SetUpgradeSettingsCommand},
        ports::{AcceptedUpgrade, UpgradeProgress, UpgradeService},
        run::{InFlightUpgrade, UpgradeRun, UpgradeRunId, UpgradeTrigger},
        run_ports::UpgradeRunRepository,
        service::{ConfigurationChange, UpgradeServiceImpl, upgrade_step_payload},
    },
    user::ports::UserRepository,
};
use autharie_macros::transactional;
use autharie_postgres::organisation::PostgresOrganisationRepository;

use crate::{AutharieService, infrastructure::role::permissions_in, policy::AuthariePolicy};

impl AutharieService {
    #[transactional(deployment, release, upgrade_run)]
    async fn overdue_upgrade_runs(&self) -> Result<Vec<UpgradeRun>, CoreError> {
        UpgradeServiceImpl::new(
            deployment_repository,
            release_repository,
            upgrade_run_repository,
            PostgresOrganisationRepository::new(&tx),
            AuthariePolicy::new(permissions_in(&tx)),
        )
        .overdue_runs(chrono::Utc::now())
        .await
    }

    #[transactional(deployment, release, upgrade_run)]
    async fn fail_overdue_upgrade(&self, run_id: UpgradeRunId) -> Result<bool, CoreError> {
        UpgradeServiceImpl::new(
            deployment_repository,
            release_repository,
            upgrade_run_repository,
            PostgresOrganisationRepository::new(&tx),
            AuthariePolicy::new(permissions_in(&tx)),
        )
        .fail_overdue_run(run_id, chrono::Utc::now())
        .await
    }
}

impl UpgradeService for AutharieService {
    #[transactional(deployment, release, upgrade_run)]
    async fn upgrade_in_flight(
        &self,
        organisation_id: autharie_domain::organisation::OrganisationId,
        deployment_id: autharie_domain::deployments::DeploymentId,
    ) -> Result<Option<InFlightUpgrade>, CoreError> {
        UpgradeServiceImpl::new(
            deployment_repository,
            release_repository,
            upgrade_run_repository,
            PostgresOrganisationRepository::new(&tx),
            AuthariePolicy::new(permissions_in(&tx)),
        )
        .upgrade_in_flight(organisation_id, deployment_id)
        .await
    }

    async fn fail_overdue_upgrades(&self) -> Result<usize, CoreError> {
        let mut failed = 0;
        for run in self.overdue_upgrade_runs().await? {
            match self.fail_overdue_upgrade(run.id).await {
                Ok(true) => failed += 1,
                Ok(false) => {}
                Err(err) => {
                    tracing::error!(%err, run = %run.id.0, "failed to fail an overdue upgrade")
                }
            }
        }
        Ok(failed)
    }

    #[transactional(deployment, release, upgrade_run)]
    async fn advance_upgrade(
        &self,
        deployment_id: autharie_domain::deployments::DeploymentId,
    ) -> Result<UpgradeProgress, CoreError> {
        UpgradeServiceImpl::new(
            deployment_repository,
            release_repository,
            upgrade_run_repository,
            PostgresOrganisationRepository::new(&tx),
            AuthariePolicy::new(permissions_in(&tx)),
        )
        .advance_upgrade(deployment_id)
        .await
    }

    #[transactional(deployment, release, upgrade_run, user, audit)]
    async fn set_upgrade_settings(
        &self,
        identity: Identity,
        command: SetUpgradeSettingsCommand,
    ) -> Result<Deployment, CoreError> {
        // Resolved before the settings move, so an identity the platform
        // cannot name fails without having changed anything.
        let actor = audit_actor(&identity, &user_repository).await?;

        let applied = UpgradeServiceImpl::new(
            deployment_repository,
            release_repository,
            upgrade_run_repository,
            PostgresOrganisationRepository::new(&tx),
            AuthariePolicy::new(permissions_in(&tx)),
        )
        .apply_upgrade_settings(identity, command)
        .await?;

        // In the same transaction as the write it describes, for the reason
        // the upgrade path records its action in one: an entry that outlives a
        // rolled-back change is a statement about something that never
        // happened, made by the one record nobody may correct afterwards.
        let audit = AuditServiceImpl::new(audit_repository, permissions_in(&tx));

        for ConfigurationChange { action, change } in applied.configuration_changes()? {
            audit
                .record(
                    RecordAuditEntryCommand::new(
                        applied.after.organisation_id,
                        actor.clone(),
                        action,
                        AuditTarget {
                            kind: AuditTargetKind::Deployment,
                            id: applied.after.id.0,
                        },
                    )
                    .with_change(change),
                )
                .await?;
        }

        Ok(applied.after)
    }

    #[transactional(deployment, release, action, upgrade_run, user, audit)]
    async fn request_upgrade(
        &self,
        identity: Identity,
        command: RequestUpgradeCommand,
    ) -> Result<AcceptedUpgrade, CoreError> {
        // Resolved before the upgrade is accepted, so an identity the platform
        // cannot name fails without having moved anything. A run that cannot
        // say who asked is the one thing this record exists to prevent.
        autharie_domain::api_tokens::service::refuse_api_token(&identity)?;

        let asked_by = user_repository
            .find_by_sub(identity.id())
            .await?
            .ok_or(CoreError::InvalidIdentity)?;

        // The provider reads roles through the surrounding transaction, so a
        // permission check cannot miss a role the same transaction wrote.
        let accepted = UpgradeServiceImpl::new(
            deployment_repository,
            release_repository,
            autharie_postgres::upgrades::PostgresUpgradeRunRepository::new(&tx),
            PostgresOrganisationRepository::new(&tx),
            AuthariePolicy::new(permissions_in(&tx)),
        )
        .request_upgrade(identity, command)
        .await?;

        // The run is the history the deployment row cannot keep: its status
        // and version hold one attempt at a time, so the moment a second
        // upgrade starts the first stops being visible anywhere else.
        let run = UpgradeRun::start(
            UpgradeRunId(uuid::Uuid::new_v4()),
            &accepted,
            UpgradeTrigger::Manual { by: asked_by.id },
            chrono::Utc::now(),
        );
        let run_id = run.id;
        upgrade_run_repository.insert(run).await?;

        // Recorded in the same transaction as the status change, for the
        // reason the create and delete paths record one: an action that
        // outlives a rolled-back upgrade would have Genesis move a version the
        // control plane never accepted.
        ActionServiceImpl::new(action_repository)
            .record_action(RecordActionCommand::new(
                accepted.deployment.id,
                accepted.deployment.dataplane_id,
                ActionType("deployment.upgrade".to_string()),
                ActionTarget {
                    kind: TargetKind::Deployment,
                    id: accepted.deployment.id.0,
                },
                ActionPayload {
                    data: upgrade_step_payload(run_id, &accepted.deployment, accepted.first_step()),
                },
                ActionVersion(1),
                ActionSource::System,
            ))
            .await?;

        // The action above says what the data plane was told to do; this says
        // who decided it. They answer different questions, and the second one
        // survives the action being pruned.
        let approved = ConfigurationChange::upgrade_approved(&accepted)?;
        AuditServiceImpl::new(audit_repository, permissions_in(&tx))
            .record(
                RecordAuditEntryCommand::new(
                    accepted.deployment.organisation_id,
                    AuditActor::User {
                        user_id: asked_by.id.0,
                        agent: None,
                    },
                    approved.action,
                    AuditTarget {
                        kind: AuditTargetKind::Deployment,
                        id: accepted.deployment.id.0,
                    },
                )
                .with_change(approved.change),
            )
            .await?;

        Ok(accepted)
    }
}
