use autharie_auth::Identity;
use autharie_core::announcements::ports::AnnouncementService;
use axum::{
    Extension,
    extract::{Query, State},
};
use axum_extra::routing::TypedPath;

use crate::{
    errors::ApiError,
    handlers::announcements::{ListAnnouncementsQuery, ListAnnouncementsResponse},
    response::Response,
    state::AppState,
};

#[derive(TypedPath)]
#[typed_path("/announcements")]
pub struct ListAnnouncementsRoute;

#[utoipa::path(
    get,
    path = "",
    summary = "list the announcements meant for the caller",
    tag = "announcements",
    description = "What was added to Autharie, newest publication first. Only announcements \
                   that are live and whose audience includes the caller are returned: never a \
                   draft, a scheduled or an expired one. Paginated with a keyset cursor; \
                   `limit` is between 1 and 50 and defaults to 20.",
    params(ListAnnouncementsQuery),
    responses(
        (status = 200, description = "Live announcements, newest first", body = ListAnnouncementsResponse),
        (status = 400, description = "The cursor is not one this API issued", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn list_announcements_handler(
    _: ListAnnouncementsRoute,
    Query(query): Query<ListAnnouncementsQuery>,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<ListAnnouncementsResponse>, ApiError> {
    let page = state
        .service
        .list_published_announcements(identity, query.into())
        .await?;

    Ok(Response::OK(page.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{app_state, user_identity};

    #[tokio::test]
    async fn list_announcements_maps_service_error() {
        let result = list_announcements_handler(
            ListAnnouncementsRoute,
            Query(ListAnnouncementsQuery {
                cursor: None,
                limit: None,
            }),
            State(app_state()),
            Extension(user_identity("user-1")),
        )
        .await;

        assert!(matches!(result, Err(ApiError::InternalServerError { .. })));
    }
}
