use std::time::Duration;

use autharie_core::{
    CoreError,
    support::{OutboxEntry, ports::SupportService},
};
use chrono::{DateTime, Utc};
use tokio::time::interval;
use tracing::{error, info, instrument, warn};

use crate::{shutdown::Passes, state::AppState, support::SupportRuntime};

const EVERY: Duration = Duration::from_secs(15);

pub async fn run_support_outbox(state: AppState) {
    if state.support.is_none() {
        info!("no support endpoint configured, support events stay queued");
        return;
    }

    let mut passes = Passes::new(interval(EVERY));

    while passes.next().await {
        deliver_support_events_once(&state).await;
    }
}

pub async fn tick(state: &AppState, now: DateTime<Utc>) -> Result<usize, CoreError> {
    match state.support.as_deref() {
        Some(runtime) => deliver_due(&state.service, runtime, now).await,
        None => Ok(0),
    }
}

pub async fn deliver_due<S: SupportService>(
    service: &S,
    runtime: &SupportRuntime,
    now: DateTime<Utc>,
) -> Result<usize, CoreError> {
    let entries = service.claim_due_events(now).await?;
    let handled = entries.len();

    for entry in &entries {
        if let Err(err) = deliver_one(service, runtime, entry, now).await {
            error!(%err, event = %entry.id, "failed to record a support delivery");
        }
    }

    Ok(handled)
}

async fn deliver_one<S: SupportService>(
    service: &S,
    runtime: &SupportRuntime,
    entry: &OutboxEntry,
    now: DateTime<Utc>,
) -> Result<(), CoreError> {
    let body = serde_json::to_vec(&entry.payload)
        .map_err(|e| CoreError::InternalError(format!("cannot serialise the event: {e}")))?;

    match runtime
        .deliver(entry.kind.as_str(), entry.id.0, &body)
        .await
    {
        Ok(()) => service.mark_event_sent(entry.id, now).await,
        Err(failure) => {
            warn!(event = %entry.id, attempts = entry.attempts + 1, %failure, "support delivery failed");
            service
                .mark_event_failed(entry, &failure.to_string(), now)
                .await
        }
    }
}

#[instrument(name = "support_outbox_delivery", skip_all, fields(otel.kind = "internal"))]
async fn deliver_support_events_once(state: &AppState) {
    match tick(state, Utc::now()).await {
        Ok(0) => {}
        Ok(handled) => info!(handled, "handled support events"),
        Err(err) => error!(%err, "failed to deliver support events"),
    }
}
