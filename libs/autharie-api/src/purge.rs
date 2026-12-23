use std::time::Duration;

use autharie_core::archive_retention::PurgeReport;
use autharie_s3::S3ObjectStore;
use tokio::time::interval;
use tracing::{error, info, instrument};

use crate::{shutdown::Passes, state::AppState};

/// How often the purge runs. The retention window is measured in days, so the
/// exact moment a row goes does not matter -- only that it eventually does.
const EVERY: Duration = Duration::from_secs(60 * 60);

/// Reachability check retention: one day more than the 30-day availability window, so the oldest check kept still reaches the window start.
const REACHABILITY_CHECK_RETENTION_DAYS: i64 = 31;

/// Removes deployments whose tear-down was confirmed longer ago than the
/// retention window, and purges reachability check history older than the
/// retention window.
///
/// Runs beside the server rather than on a request: nothing a caller does
/// should be the thing that finally clears rows, and a deployment removed
/// months ago has no request to hang off.
pub async fn purge_deleted_deployments(state: AppState, archives: Option<S3ObjectStore>) {
    let deployment_retention = state.service.deleted_retention();

    if deployment_retention <= chrono::Duration::zero() {
        info!("deleted deployments are kept indefinitely");
    } else {
        info!(
            days = deployment_retention.num_days(),
            "purging deleted deployments"
        );
    }

    let check_retention = chrono::Duration::days(REACHABILITY_CHECK_RETENTION_DAYS);
    info!(
        days = check_retention.num_days(),
        "purging reachability checks"
    );

    let mut passes = Passes::new(interval(EVERY));

    while passes.next().await {
        purge_deleted_deployments_once(
            &state,
            archives.as_ref(),
            deployment_retention,
            check_retention,
        )
        .await;
    }
}

#[instrument(name = "purge_deleted_deployments", skip_all, fields(otel.kind = "internal"))]
async fn purge_deleted_deployments_once(
    state: &AppState,
    archives: Option<&S3ObjectStore>,
    deployment_retention: chrono::Duration,
    check_retention: chrono::Duration,
) {
    // Purge deleted deployments if retention is configured
    if deployment_retention > chrono::Duration::zero() {
        match state
            .service
            .purge_deleted_deployments(archives, deployment_retention)
            .await
        {
            Ok(report) => {
                if report != PurgeReport::default() {
                    info!(
                        purged = report.purged,
                        objects = report.objects,
                        "removed deployments past their retention"
                    );
                }
                if report.failed > 0 {
                    error!(
                        failed = report.failed,
                        "deployments past their retention could not be purged"
                    );
                }
            }
            Err(err) => error!(%err, "failed to purge deleted deployments"),
        }
    }

    // Purge old reachability checks
    match state
        .service
        .purge_old_reachability_checks(check_retention)
        .await
    {
        Ok(0) => {}
        Ok(purged) => info!(purged, "removed reachability checks past their retention"),
        Err(err) => error!(%err, "failed to purge reachability checks"),
    }
}

const CREDENTIALS_EVERY: Duration = Duration::from_secs(60);

pub async fn purge_expired_agent_credentials(state: AppState) {
    let mut passes = Passes::new(interval(CREDENTIALS_EVERY));

    while passes.next().await {
        purge_expired_agent_credentials_once(&state).await;
    }
}

#[instrument(name = "purge_expired_agent_credentials", skip_all, fields(otel.kind = "internal"))]
async fn purge_expired_agent_credentials_once(state: &AppState) {
    match state.service.purge_expired_agent_credentials().await {
        Ok(0) => {}
        Ok(purged) => info!(purged, "removed agent credentials past their lifetime"),
        Err(err) => error!(%err, "failed to purge agent credentials"),
    }
}
