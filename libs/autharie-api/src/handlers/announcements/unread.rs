use autharie_auth::Identity;
use autharie_core::announcements::ports::AnnouncementService;
use axum::{Extension, extract::State};
use axum_extra::routing::TypedPath;

use crate::{
    errors::ApiError, handlers::announcements::UnreadAnnouncementsResponse, response::Response,
    state::AppState,
};

#[derive(TypedPath)]
#[typed_path("/announcements/unread")]
pub struct UnreadAnnouncementsRoute;

#[utoipa::path(
    get,
    path = "/unread",
    summary = "count the announcements the caller has not read",
    tag = "announcements",
    description = "Announcements that are live, meant for the caller, published after the \
                   caller's account was created, and that the caller has not read. `important` \
                   is the newest of them flagged important, to show once in a dialog.",
    responses(
        (status = 200, description = "The unread count and the important announcement to show", body = UnreadAnnouncementsResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn unread_announcements_handler(
    _: UnreadAnnouncementsRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<UnreadAnnouncementsResponse>, ApiError> {
    let unread = state.service.unread_announcements(identity).await?;

    Ok(Response::OK(unread.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{app_state, user_identity};

    #[tokio::test]
    async fn unread_announcements_maps_service_error() {
        let result = unread_announcements_handler(
            UnreadAnnouncementsRoute,
            State(app_state()),
            Extension(user_identity("user-1")),
        )
        .await;

        assert!(matches!(result, Err(ApiError::InternalServerError { .. })));
    }
}
