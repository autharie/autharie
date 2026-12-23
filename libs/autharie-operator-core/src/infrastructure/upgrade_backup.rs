//! The backup taken right before an instance changes version.
//!
//! The nightly one can be a day old, and what an upgrade needs is a way back to the minute
//! before the new version ran its migrations. The two database modes have two ways to get
//! there, each being the one their nightly backups already use.

use autharie_crds::v1alpha::identity_instance::{DatabaseMode, IdentityInstance};
use autharie_crds::v1alpha::identity_instance_backup::{
    IdentityInstanceBackup, IdentityInstanceBackupSpec, IdentityInstanceBackupStatus,
};
use autharie_crds::v1alpha::identity_instance_upgrade::IdentityInstanceUpgrade;
use k8s_openapi::api::batch::v1::{CronJob, Job, JobSpec};
use kube::api::{ObjectMeta, PostParams};
use kube::{Api, Client, Resource, ResourceExt};

use crate::domain::OperatorError;
use crate::infrastructure::dumps::cronjob_name;
use crate::infrastructure::identity_instance_upgrade::BACKUP_DEADLINE;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum BackupProgress {
    UnderWay,
    Taken,
    Failed(String),
}

/// Starts the backup of this upgrade on the first call, and says where it stands on the
/// next ones.
pub(super) async fn back_up(
    client: &Client,
    upgrade: &IdentityInstanceUpgrade,
    instance: &IdentityInstance,
    namespace: &str,
) -> Result<BackupProgress, OperatorError> {
    match instance.spec.database.mode {
        DatabaseMode::Shared => dump(client, upgrade, instance, namespace).await,
        DatabaseMode::ManagedCluster => archive(client, upgrade, instance, namespace).await,
    }
}

async fn dump(
    client: &Client,
    upgrade: &IdentityInstanceUpgrade,
    instance: &IdentityInstance,
    namespace: &str,
) -> Result<BackupProgress, OperatorError> {
    let jobs: Api<Job> = Api::namespaced(client.clone(), namespace);
    let nightly = cronjob_name(&instance.name_any());
    let name = format!("{nightly}-{}", suffix(upgrade));

    if let Some(job) = jobs.get_opt(&name).await.map_err(kube_error)? {
        return Ok(dump_progress(&job));
    }

    // Applied by the instance controller, last of all its resources: an instance that is
    // only just up may not have it yet.
    let cronjobs: Api<CronJob> = Api::namespaced(client.clone(), namespace);
    let Some(cronjob) = cronjobs.get_opt(&nightly).await.map_err(kube_error)? else {
        return Ok(BackupProgress::UnderWay);
    };
    let Some(spec) = cronjob.spec.and_then(|spec| spec.job_template.spec) else {
        return Ok(BackupProgress::Failed(format!(
            "`{nightly}` does not say how to dump the database"
        )));
    };

    created(
        jobs.create(
            &PostParams::default(),
            &dump_job(name, spec, upgrade, namespace),
        )
        .await,
    )
}

/// Owned by the upgrade, so that it goes with it. The dump itself is in the object store.
fn dump_job(
    name: String,
    nightly: JobSpec,
    upgrade: &IdentityInstanceUpgrade,
    namespace: &str,
) -> Job {
    let labels = nightly
        .template
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.labels.clone());

    Job {
        metadata: ObjectMeta {
            name: Some(name),
            namespace: Some(namespace.to_string()),
            labels,
            owner_references: upgrade.controller_owner_ref(&()).map(|owner| vec![owner]),
            ..Default::default()
        },
        spec: Some(JobSpec {
            active_deadline_seconds: i64::try_from(BACKUP_DEADLINE.as_secs()).ok(),
            ..nightly
        }),
        status: None,
    }
}

fn dump_progress(job: &Job) -> BackupProgress {
    let Some(status) = job.status.as_ref() else {
        return BackupProgress::UnderWay;
    };
    if status.succeeded.unwrap_or_default() > 0 {
        return BackupProgress::Taken;
    }
    let failure = status
        .conditions
        .iter()
        .flatten()
        .find(|condition| condition.type_ == "Failed" && condition.status == "True");

    match failure {
        Some(condition) => BackupProgress::Failed(format!(
            "the dump failed: {}",
            condition
                .message
                .as_deref()
                .or(condition.reason.as_deref())
                .unwrap_or("no reason given")
        )),
        None => BackupProgress::UnderWay,
    }
}

async fn archive(
    client: &Client,
    upgrade: &IdentityInstanceUpgrade,
    instance: &IdentityInstance,
    namespace: &str,
) -> Result<BackupProgress, OperatorError> {
    let backups: Api<IdentityInstanceBackup> = Api::namespaced(client.clone(), namespace);
    let name = format!("{}-pre-{}", instance.name_any(), suffix(upgrade));

    if let Some(backup) = backups.get_opt(&name).await.map_err(kube_error)? {
        return Ok(archive_progress(backup.status.as_ref()));
    }

    // Without an owner, unlike the dump job: this resource is what the archive is reported
    // to the control plane from, and it has to outlive the upgrade for that.
    let mut backup = IdentityInstanceBackup::new(
        &name,
        IdentityInstanceBackupSpec {
            identity_instance_ref: upgrade.spec.identity_instance_ref.clone(),
            method: Default::default(),
        },
    );
    backup.metadata.namespace = Some(namespace.to_string());

    created(backups.create(&PostParams::default(), &backup).await)
}

fn archive_progress(status: Option<&IdentityInstanceBackupStatus>) -> BackupProgress {
    let Some(status) = status else {
        return BackupProgress::UnderWay;
    };
    if let Some(error) = &status.error {
        return BackupProgress::Failed(format!("the archive failed: {error}"));
    }
    if status.stopped_at.is_some() {
        return BackupProgress::Taken;
    }
    BackupProgress::UnderWay
}

/// Tells the backup of this upgrade from the one of a retry, which is another resource
/// under the same name. Short enough for the name to stay a valid label value.
fn suffix(upgrade: &IdentityInstanceUpgrade) -> String {
    upgrade
        .uid()
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect()
}

fn created<T>(answer: Result<T, kube::Error>) -> Result<BackupProgress, OperatorError> {
    match answer {
        Ok(_) => Ok(BackupProgress::UnderWay),
        Err(kube::Error::Api(response)) if response.code == 409 => Ok(BackupProgress::UnderWay),
        Err(error) => Err(kube_error(error)),
    }
}

fn kube_error(error: kube::Error) -> OperatorError {
    OperatorError::Kube {
        message: error.to_string(),
    }
}
