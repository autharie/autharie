use std::time::Duration;

use autharie_auth::Identity;
use autharie_core::oncall::events::OncallEvent;
use axum::{
    Extension, Json,
    extract::{Query, State},
};
use axum_extra::routing::TypedPath;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::time::{Instant, sleep};
use utoipa::{IntoParams, ToSchema};

use crate::{errors::ApiError, response::Response, state::AppState};

const MAX_WAIT_SECONDS: u64 = 25;
const POLL_EVERY: Duration = Duration::from_secs(1);

fn default_limit() -> usize {
    100
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct OncallEventsResponse {
    data: Vec<OncallEvent>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OncallEventsQuery {
    /// Return the events whose sequence is greater than this one.
    #[serde(default)]
    after: i64,

    /// Between 1 and 100 events.
    #[serde(default = "default_limit")]
    limit: usize,

    /// Seconds to wait for an event when there is none yet, up to 25.
    #[serde(default)]
    wait: u64,
}

#[derive(Deserialize, ToSchema)]
pub struct ConfirmOncallEventsRequest {
    /// The highest sequence the client has processed.
    sequence: i64,
}

#[derive(Serialize, ToSchema, PartialEq, Debug)]
pub struct OncallCursorResponse {
    sequence: i64,
}

#[derive(TypedPath)]
#[typed_path("/platform/oncall/events")]
pub struct OncallEventsRoute;

#[derive(TypedPath)]
#[typed_path("/platform/oncall/events/ack")]
pub struct OncallEventsAckRoute;

#[derive(TypedPath)]
#[typed_path("/platform/oncall/events/cursor")]
pub struct OncallEventsCursorRoute;

#[utoipa::path(
    get,
    path = "/oncall/events",
    summary = "read the on-call event feed",
    tag = "platform",
    description = "Events after a sequence, oldest first. With `wait`, the call holds until an \
                   event appears or the delay passes, and answers with an empty list in the \
                   latter case. Requires view_estate.",
    params(OncallEventsQuery),
    responses(
        (status = 200, description = "The events, possibly none", body = OncallEventsResponse),
        (status = 400, description = "Invalid after, limit or wait", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold view_estate", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn list_oncall_events_handler(
    _: OncallEventsRoute,
    Query(query): Query<OncallEventsQuery>,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<OncallEventsResponse>, ApiError> {
    if query.wait > MAX_WAIT_SECONDS {
        return Err(ApiError::BadRequest {
            reason: format!("wait must be at most {MAX_WAIT_SECONDS} seconds"),
        });
    }

    let deadline = Instant::now() + Duration::from_secs(query.wait);

    loop {
        let events = state
            .service
            .list_oncall_events(identity.clone(), query.after, query.limit)
            .await?;

        if !events.is_empty() || Instant::now() + POLL_EVERY > deadline {
            return Ok(Response::OK(OncallEventsResponse { data: events }));
        }

        sleep(POLL_EVERY).await;
    }
}

#[utoipa::path(
    post,
    path = "/oncall/events/ack",
    summary = "confirm how far the feed has been processed",
    tag = "platform",
    description = "Stores the highest sequence the caller has processed, so that it resumes \
                   from there after a restart. The stored sequence never goes back. Requires \
                   view_estate.",
    request_body = ConfirmOncallEventsRequest,
    responses(
        (status = 200, description = "The stored sequence", body = OncallCursorResponse),
        (status = 400, description = "Negative sequence", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold view_estate", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn confirm_oncall_events_handler(
    _: OncallEventsAckRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<ConfirmOncallEventsRequest>,
) -> Result<Response<OncallCursorResponse>, ApiError> {
    let sequence = state
        .service
        .confirm_oncall_events(identity, request.sequence, Utc::now())
        .await?;

    Ok(Response::OK(OncallCursorResponse { sequence }))
}

#[utoipa::path(
    get,
    path = "/oncall/events/cursor",
    summary = "read the last confirmed sequence",
    tag = "platform",
    description = "The sequence the caller last confirmed, zero if it never did. Requires \
                   view_estate.",
    responses(
        (status = 200, description = "The stored sequence", body = OncallCursorResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold view_estate", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn oncall_cursor_handler(
    _: OncallEventsCursorRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<OncallCursorResponse>, ApiError> {
    let sequence = state.service.oncall_cursor(identity).await?;

    Ok(Response::OK(OncallCursorResponse { sequence }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{app_state, user_identity};

    #[tokio::test]
    async fn a_wait_beyond_the_maximum_is_refused() {
        let result = list_oncall_events_handler(
            OncallEventsRoute,
            Query(OncallEventsQuery {
                after: 0,
                limit: 100,
                wait: MAX_WAIT_SECONDS + 1,
            }),
            State(app_state()),
            Extension(user_identity("bot-1")),
        )
        .await;

        assert!(matches!(result, Err(ApiError::BadRequest { .. })));
    }
}
