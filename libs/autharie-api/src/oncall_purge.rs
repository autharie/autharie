use std::time::Duration;

use autharie_core::AutharieService;
use chrono::Utc;
use tokio::time::interval;
use tracing::{error, info, instrument};

use crate::shutdown::Passes;

const EVERY: Duration = Duration::from_secs(60 * 60);

pub async fn run_oncall_event_purge(service: AutharieService) {
    let mut passes = Passes::new(interval(EVERY));

    while passes.next().await {
        purge_once(&service).await;
    }
}

#[instrument(name = "purge_confirmed_oncall_events", skip_all, fields(otel.kind = "internal"))]
async fn purge_once(service: &AutharieService) {
    match service.purge_confirmed_oncall_events(Utc::now()).await {
        Ok(0) => {}
        Ok(purged) => info!(
            purged,
            "removed on-call events every consumer has confirmed"
        ),
        Err(err) => error!(%err, "failed to purge on-call events"),
    }
}
