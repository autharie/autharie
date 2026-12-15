use std::time::Duration;

use autharie_core::upgrades::ports::UpgradeService;
use tokio::time::interval;
use tracing::{error, info, instrument};

use crate::state::AppState;

const EVERY: Duration = Duration::from_secs(5 * 60);

pub async fn fail_overdue_upgrades(state: AppState) {
    let mut ticker = interval(EVERY);

    loop {
        ticker.tick().await;

        fail_overdue_upgrades_once(&state).await;
    }
}

#[instrument(name = "fail_overdue_upgrades", skip_all, fields(otel.kind = "internal"))]
async fn fail_overdue_upgrades_once(state: &AppState) {
    match state.service.fail_overdue_upgrades().await {
        Ok(0) => {}
        Ok(failed) => info!(failed, "failed upgrades the data plane never settled"),
        Err(err) => error!(%err, "failed to sweep for overdue upgrades"),
    }
}
