use autharie_auth::Identity;
use autharie_core::announcements::{AnnouncementId, ports::AnnouncementService};
use axum::{Extension, extract::State};
use axum_extra::routing::TypedPath;
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath)]
#[typed_path("/announcements/seen")]
pub struct AnnouncementsSeenRoute;

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/announcements/{announcement_id}/seen")]
pub struct AnnouncementSeenRoute {
    pub announcement_id: Uuid,
}

#[utoipa::path(
    put,
    path = "/seen",
    summary = "record that the caller opened the announcements",
    tag = "announcements",
    description = "Records a read for every announcement that is live and meant for the \
                   caller. They stop counting as unread.",
    responses(
        (status = 204, description = "The reads were recorded"),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn mark_announcements_seen_handler(
    _: AnnouncementsSeenRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<()>, ApiError> {
    state.service.mark_announcements_seen(identity).await?;

    Ok(Response::NoContent)
}

#[utoipa::path(
    put,
    path = "/{announcement_id}/seen",
    summary = "record that the caller was shown one announcement",
    tag = "announcements",
    description = "Records a read for this announcement alone, which is what closing the \
                   dialog of an important announcement does. Recorded once: calling it again \
                   changes nothing.",
    params(AnnouncementSeenRoute),
    responses(
        (status = 204, description = "The read was recorded"),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 404, description = "No such announcement, or not one the caller can see", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn mark_announcement_seen_handler(
    AnnouncementSeenRoute { announcement_id }: AnnouncementSeenRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<()>, ApiError> {
    state
        .service
        .mark_announcement_seen(identity, AnnouncementId(announcement_id))
        .await?;

    Ok(Response::NoContent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{app_state, user_identity};

    #[tokio::test]
    async fn mark_announcements_seen_maps_service_error() {
        let result = mark_announcements_seen_handler(
            AnnouncementsSeenRoute,
            State(app_state()),
            Extension(user_identity("user-1")),
        )
        .await;

        assert!(matches!(result, Err(ApiError::InternalServerError { .. })));
    }

    #[tokio::test]
    async fn mark_announcement_seen_maps_service_error() {
        let result = mark_announcement_seen_handler(
            AnnouncementSeenRoute {
                announcement_id: Uuid::nil(),
            },
            State(app_state()),
            Extension(user_identity("user-1")),
        )
        .await;

        assert!(matches!(result, Err(ApiError::InternalServerError { .. })));
    }
}
