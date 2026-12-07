use autharie_auth::Identity;
use autharie_core::announcements::ports::AnnouncementService;
use axum::{Extension, extract::State};
use axum_extra::routing::TypedPath;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath)]
#[typed_path("/announcements/seen")]
pub struct AnnouncementsSeenRoute;

#[utoipa::path(
    put,
    path = "/seen",
    summary = "record that the caller opened the announcements",
    tag = "announcements",
    description = "Stores the current time as the caller's last visit. Every announcement \
                   published up to now stops counting as unread.",
    responses(
        (status = 204, description = "The visit was recorded"),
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

        assert!(matches!(result, Err(ApiError::Unknown { .. })));
    }
}
