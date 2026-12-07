use autharie_auth::Identity;
use autharie_core::announcements::{
    AnnouncementId,
    commands::{CreateAnnouncementCommand, UpdateAnnouncementCommand},
    ports::AnnouncementService,
};
use axum::{
    Extension, Json,
    extract::{Query, State},
};
use axum_extra::routing::TypedPath;
use serde::{Deserialize, Deserializer};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{
    errors::ApiError,
    handlers::announcements::{
        AnnouncementResponse, ListAnnouncementsQuery, ListAnnouncementsResponse,
    },
    response::Response,
    state::AppState,
};

#[derive(TypedPath)]
#[typed_path("/platform/announcements")]
pub struct PlatformAnnouncementsRoute;

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/announcements/{announcement_id}")]
pub struct PlatformAnnouncementRoute {
    pub announcement_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/announcements/{announcement_id}/status")]
pub struct PlatformAnnouncementStatusRoute {
    pub announcement_id: Uuid,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateAnnouncementRequest {
    pub title: String,
    pub body: String,
    pub link: Option<String>,
}

fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateAnnouncementRequest {
    pub title: Option<String>,
    pub body: Option<String>,
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<String>, nullable)]
    pub link: Option<Option<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PublishedStatus {
    Published,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SetAnnouncementStatusRequest {
    pub status: PublishedStatus,
}

#[utoipa::path(
    get,
    path = "/announcements",
    summary = "list every announcement, drafts included",
    tag = "platform",
    description = "Newest creation first. Paginated with a keyset cursor; `limit` is between 1 \
                   and 50 and defaults to 20. Requires view_estate.",
    params(ListAnnouncementsQuery),
    responses(
        (status = 200, description = "Every announcement, newest first", body = ListAnnouncementsResponse),
        (status = 400, description = "The cursor is not one this API issued", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "This needs the view_estate right", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn list_platform_announcements_handler(
    _: PlatformAnnouncementsRoute,
    Query(query): Query<ListAnnouncementsQuery>,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<ListAnnouncementsResponse>, ApiError> {
    let page = state
        .service
        .list_all_announcements(identity, query.into())
        .await?;

    Ok(Response::OK(page.into()))
}

#[utoipa::path(
    post,
    path = "/announcements",
    summary = "write an announcement",
    tag = "platform",
    description = "Stored as a draft that no user sees until it is published. Title is 1 to 120 \
                   characters, body 1 to 2000, link an absolute https URL of at most 500, each \
                   counted after trimming. Requires operate_fleet.",
    request_body = CreateAnnouncementRequest,
    responses(
        (status = 201, description = "The draft", body = AnnouncementResponse),
        (status = 400, description = "A field is outside its bounds; the message names it", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "This needs the operate_fleet right", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn create_announcement_handler(
    _: PlatformAnnouncementsRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<CreateAnnouncementRequest>,
) -> Result<Response<AnnouncementResponse>, ApiError> {
    let announcement = state
        .service
        .create_announcement(
            identity,
            CreateAnnouncementCommand {
                title: request.title,
                body: request.body,
                link: request.link,
            },
        )
        .await?;

    Ok(Response::Created(AnnouncementResponse {
        data: announcement.into(),
    }))
}

#[utoipa::path(
    patch,
    path = "/announcements/{announcement_id}",
    summary = "edit an announcement",
    tag = "platform",
    description = "Any of title, body and link. A field left out stays as it is; `link: null` \
                   removes the link. Never changes the status or the publication date, so \
                   editing a published announcement does not make it unread again. Requires \
                   operate_fleet.",
    params(PlatformAnnouncementRoute),
    request_body = UpdateAnnouncementRequest,
    responses(
        (status = 200, description = "The announcement as it now reads", body = AnnouncementResponse),
        (status = 400, description = "A field is outside its bounds; the message names it", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "This needs the operate_fleet right", body = ApiError),
        (status = 404, description = "No such announcement", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn update_announcement_handler(
    PlatformAnnouncementRoute { announcement_id }: PlatformAnnouncementRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<UpdateAnnouncementRequest>,
) -> Result<Response<AnnouncementResponse>, ApiError> {
    let announcement = state
        .service
        .update_announcement(
            identity,
            AnnouncementId(announcement_id),
            UpdateAnnouncementCommand {
                title: request.title,
                body: request.body,
                link: request.link,
            },
        )
        .await?;

    Ok(Response::OK(AnnouncementResponse {
        data: announcement.into(),
    }))
}

#[utoipa::path(
    put,
    path = "/announcements/{announcement_id}/status",
    summary = "publish an announcement",
    tag = "platform",
    description = "Moves a draft to published, which shows it to every signed-in user. A status \
                   only moves forward: taking an announcement back means deleting it. Requires \
                   operate_fleet.",
    params(PlatformAnnouncementStatusRoute),
    request_body = SetAnnouncementStatusRequest,
    responses(
        (status = 200, description = "The published announcement", body = AnnouncementResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "This needs the operate_fleet right", body = ApiError),
        (status = 404, description = "No such announcement", body = ApiError),
        (status = 409, description = "The announcement is already published", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn publish_announcement_handler(
    PlatformAnnouncementStatusRoute { announcement_id }: PlatformAnnouncementStatusRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<SetAnnouncementStatusRequest>,
) -> Result<Response<AnnouncementResponse>, ApiError> {
    let PublishedStatus::Published = request.status;

    let announcement = state
        .service
        .publish_announcement(identity, AnnouncementId(announcement_id))
        .await?;

    Ok(Response::OK(AnnouncementResponse {
        data: announcement.into(),
    }))
}

#[utoipa::path(
    delete,
    path = "/announcements/{announcement_id}",
    summary = "delete an announcement",
    tag = "platform",
    description = "Allowed in either status. A published announcement disappears for every \
                   user. Requires operate_fleet.",
    params(PlatformAnnouncementRoute),
    responses(
        (status = 204, description = "The announcement is gone"),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "This needs the operate_fleet right", body = ApiError),
        (status = 404, description = "No such announcement", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn delete_announcement_handler(
    PlatformAnnouncementRoute { announcement_id }: PlatformAnnouncementRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<()>, ApiError> {
    state
        .service
        .delete_announcement(identity, AnnouncementId(announcement_id))
        .await?;

    Ok(Response::NoContent)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::test_helpers::{app_state, user_identity};

    #[test]
    fn an_absent_link_is_not_a_cleared_one() {
        let absent: UpdateAnnouncementRequest = serde_json::from_value(json!({})).unwrap();
        let cleared: UpdateAnnouncementRequest =
            serde_json::from_value(json!({ "link": null })).unwrap();
        let set: UpdateAnnouncementRequest =
            serde_json::from_value(json!({ "link": "https://a.fr" })).unwrap();

        assert_eq!(absent.link, None);
        assert_eq!(cleared.link, Some(None));
        assert_eq!(set.link, Some(Some("https://a.fr".to_string())));
    }

    #[test]
    fn unknown_fields_are_refused() {
        assert!(
            serde_json::from_value::<CreateAnnouncementRequest>(
                json!({ "title": "t", "body": "b", "audience": "all" })
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<UpdateAnnouncementRequest>(json!({ "status": "published" }))
                .is_err()
        );
        assert!(
            serde_json::from_value::<SetAnnouncementStatusRequest>(
                json!({ "status": "published", "at": "now" })
            )
            .is_err()
        );
    }

    #[test]
    fn only_published_can_be_asked_for() {
        assert!(
            serde_json::from_value::<SetAnnouncementStatusRequest>(
                json!({ "status": "published" })
            )
            .is_ok()
        );
        assert!(
            serde_json::from_value::<SetAnnouncementStatusRequest>(json!({ "status": "draft" }))
                .is_err()
        );
    }

    #[tokio::test]
    async fn list_platform_announcements_maps_service_error() {
        let result = list_platform_announcements_handler(
            PlatformAnnouncementsRoute,
            Query(ListAnnouncementsQuery {
                cursor: None,
                limit: None,
            }),
            State(app_state()),
            Extension(user_identity("operator-1")),
        )
        .await;

        assert!(matches!(result, Err(ApiError::Unknown { .. })));
    }
}
