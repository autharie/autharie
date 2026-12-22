use std::time::Duration;

use autharie_api::shutdown::Passes;
use autharie_core::AutharieService;
use tokio::time::interval;
use tracing::{error, info, instrument};

const EVERY: Duration = Duration::from_secs(30);

pub async fn purge_expired_iam_requests(service: AutharieService) {
    let mut passes = Passes::new(interval(EVERY));

    while passes.next().await {
        purge_iam_requests_once(&service).await;
    }
}

#[instrument(name = "purge_expired_iam_requests", skip_all, fields(otel.kind = "internal"))]
async fn purge_iam_requests_once(service: &AutharieService) {
    match service.purge_expired_iam_requests().await {
        Ok(0) => {}
        Ok(purged) => info!(purged, "removed iam requests past their lifetime"),
        Err(err) => error!(%err, "failed to purge iam requests"),
    }
}
