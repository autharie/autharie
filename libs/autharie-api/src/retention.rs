use std::time::Duration;

use autharie_core::archive_retention::RetentionReport;
use autharie_s3::S3ObjectStore;
use chrono::Utc;
use tokio::time::interval;
use tracing::{error, info, instrument};

use crate::{shutdown::Passes, state::AppState};

const EVERY: Duration = Duration::from_secs(6 * 60 * 60);

pub async fn apply_backup_retention(state: AppState, archives: Option<S3ObjectStore>) {
    let Some(archives) = archives else {
        info!("no archive bucket is configured, so there is no backup retention to apply");
        return;
    };

    let mut passes = Passes::new(interval(EVERY));

    while passes.next().await {
        apply_backup_retention_once(&state, &archives).await;
    }
}

#[instrument(name = "apply_backup_retention", skip_all, fields(otel.kind = "internal"))]
async fn apply_backup_retention_once(state: &AppState, archives: &S3ObjectStore) {
    match state
        .service
        .apply_backup_retention(archives, Utc::now())
        .await
    {
        Ok(report) => {
            if report != RetentionReport::default() {
                info!(
                    deployments = report.deployments,
                    archives = report.archives,
                    objects = report.objects,
                    "applied the backup retention"
                );
            }
            if report.failed > 0 {
                error!(
                    failed = report.failed,
                    "the backup retention could not be applied to some deployments"
                );
            }
        }
        Err(err) => error!(%err, "failed to apply the backup retention"),
    }
}
