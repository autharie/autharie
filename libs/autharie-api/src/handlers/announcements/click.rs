use autharie_auth::Identity;
use autharie_core::announcements::{AnnouncementId, ports::AnnouncementService};
use axum::{Extension, extract::State};
use axum_extra::routing::TypedPath;
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/announcements/{announcement_id}/click")]
pub struct AnnouncementClickRoute {
    pub announcement_id: Uuid,
}

#[utoipa::path(
    put,
    path = "/{announcement_id}/click",
    summary = "record that the caller pressed the button of an announcement",
    tag = "announcements",
    description = "Counted once per user, and also records the read. Staff only ever sees the \
                   totals.",
    params(AnnouncementClickRoute),
    responses(
        (status = 204, description = "The click was recorded"),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 404, description = "No such announcement, or not one the caller can see", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn record_announcement_click_handler(
    AnnouncementClickRoute { announcement_id }: AnnouncementClickRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<()>, ApiError> {
    state
        .service
        .record_announcement_click(identity, AnnouncementId(announcement_id))
        .await?;

    Ok(Response::NoContent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{app_state, user_identity};

    #[tokio::test]
    async fn record_announcement_click_maps_service_error() {
        let result = record_announcement_click_handler(
            AnnouncementClickRoute {
                announcement_id: Uuid::nil(),
            },
            State(app_state()),
            Extension(user_identity("user-1")),
        )
        .await;

        assert!(matches!(result, Err(ApiError::InternalServerError { .. })));
    }
}
