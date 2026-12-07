use autharie_auth::Identity;
use autharie_core::announcements::ports::AnnouncementService;
use axum::{Extension, extract::State};
use axum_extra::routing::TypedPath;
use serde::Serialize;
use utoipa::ToSchema;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(Serialize, ToSchema, PartialEq)]
pub struct UnreadCount {
    pub count: u64,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct UnreadAnnouncementsResponse {
    pub data: UnreadCount,
}

#[derive(TypedPath)]
#[typed_path("/announcements/unread")]
pub struct UnreadAnnouncementsRoute;

#[utoipa::path(
    get,
    path = "/unread",
    summary = "count the announcements the caller has not seen",
    tag = "announcements",
    description = "Published announcements whose publication is later than the caller's last \
                   `PUT /announcements/seen`, or later than the caller's account when they \
                   never opened the panel. Drafts are never counted.",
    responses(
        (status = 200, description = "The number of unread announcements", body = UnreadAnnouncementsResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn count_unread_announcements_handler(
    _: UnreadAnnouncementsRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<UnreadAnnouncementsResponse>, ApiError> {
    let count = state.service.count_unread_announcements(identity).await?;

    Ok(Response::OK(UnreadAnnouncementsResponse {
        data: UnreadCount { count },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{app_state, user_identity};

    #[tokio::test]
    async fn count_unread_announcements_maps_service_error() {
        let result = count_unread_announcements_handler(
            UnreadAnnouncementsRoute,
            State(app_state()),
            Extension(user_identity("user-1")),
        )
        .await;

        assert!(matches!(result, Err(ApiError::Unknown { .. })));
    }
}
