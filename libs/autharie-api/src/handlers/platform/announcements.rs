use autharie_auth::Identity;
use autharie_core::announcements::{
    AnnouncementCategory, AnnouncementId, MAX_IMAGE_BYTES,
    commands::{CreateAnnouncementCommand, UpdateAnnouncementCommand},
    ports::AnnouncementService,
};
use axum::{
    Extension, Json,
    body::Bytes,
    extract::{Query, State, rejection::BytesRejection},
    http::StatusCode,
    response::IntoResponse,
};
use axum_extra::routing::TypedPath;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{
    errors::ApiError,
    handlers::announcements::{
        AnnouncementAction, AnnouncementAudience, AnnouncementImageFile, AnnouncementPoint,
        ListAnnouncementsQuery, ListPlatformAnnouncementsResponse, PlatformAnnouncementResponse,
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
#[typed_path("/platform/announcements/{announcement_id}/publication")]
pub struct PlatformAnnouncementPublicationRoute {
    pub announcement_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/announcements/{announcement_id}/image")]
pub struct PlatformAnnouncementImageRoute {
    pub announcement_id: Uuid,
}

/// What the image route lets through before the domain weighs it. Above the
/// 2 MB an image may weigh, so the refusal of a heavier one is the domain's
/// and reads like every other; a body past this is cut by the server.
pub const IMAGE_BODY_LIMIT: usize = 2 * MAX_IMAGE_BYTES;

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateAnnouncementRequest {
    pub title: String,
    #[schema(value_type = AnnouncementCategory)]
    pub category: String,
    #[serde(default)]
    pub important: bool,
    pub points: Vec<AnnouncementPoint>,
    pub action: Option<AnnouncementAction>,
    pub audience: AnnouncementAudience,
    pub expires_at: Option<DateTime<Utc>>,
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
    #[schema(value_type = Option<AnnouncementCategory>)]
    pub category: Option<String>,
    pub important: Option<bool>,
    pub points: Option<Vec<AnnouncementPoint>>,
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<AnnouncementAction>, nullable)]
    pub action: Option<Option<AnnouncementAction>>,
    pub audience: Option<AnnouncementAudience>,
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<DateTime<Utc>>, nullable)]
    pub expires_at: Option<Option<DateTime<Utc>>>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PublishAnnouncementRequest {
    pub at: Option<DateTime<Utc>>,
}

#[utoipa::path(
    get,
    path = "/announcements",
    summary = "list every announcement, in every state",
    tag = "platform",
    description = "Newest creation first, each with its state at the time of the call, its \
                   audience and how many users read it and pressed its button. Paginated with \
                   a keyset cursor; `limit` is between 1 and 50 and defaults to 20. Requires \
                   view_estate.",
    params(ListAnnouncementsQuery),
    responses(
        (status = 200, description = "Every announcement, newest first", body = ListPlatformAnnouncementsResponse),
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
) -> Result<Response<ListPlatformAnnouncementsResponse>, ApiError> {
    let page = state
        .service
        .list_all_announcements(identity, query.into())
        .await?;

    Ok(Response::OK(ListPlatformAnnouncementsResponse::at(
        page,
        Utc::now(),
    )))
}

#[utoipa::path(
    post,
    path = "/announcements",
    summary = "write an announcement",
    tag = "platform",
    description = "Stored as a draft that no user sees until it is published. Title is 1 to 120 \
                   characters; 1 to 6 points, each with a title of 1 to 60 and a text of 1 to \
                   240; an action label of 1 to 30 with an absolute https URL of at most 500 or \
                   a console page such as `deployment.backups`; an audience of everyone or of \
                   1 to 200 existing organisations; an end date in the future. Lengths are \
                   counted after trimming. Requires operate_fleet.",
    request_body = CreateAnnouncementRequest,
    responses(
        (status = 201, description = "The draft", body = PlatformAnnouncementResponse),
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
) -> Result<Response<PlatformAnnouncementResponse>, ApiError> {
    let announcement = state
        .service
        .create_announcement(
            identity,
            CreateAnnouncementCommand {
                title: request.title,
                category: request.category,
                important: request.important,
                points: request.points.into_iter().map(Into::into).collect(),
                action: request.action.map(Into::into),
                audience: request.audience.into(),
                expires_at: request.expires_at,
            },
        )
        .await?;

    Ok(Response::Created(PlatformAnnouncementResponse::at(
        announcement,
        Utc::now(),
    )))
}

#[utoipa::path(
    patch,
    path = "/announcements/{announcement_id}",
    summary = "edit an announcement",
    tag = "platform",
    description = "Any of title, category, important, points, action, audience and expires_at. \
                   A field left out stays as it is; `action: null` removes the button and \
                   `expires_at: null` removes the end date. Never changes the publication, and \
                   a user who read the announcement does not find it unread again. Requires \
                   operate_fleet.",
    params(PlatformAnnouncementRoute),
    request_body = UpdateAnnouncementRequest,
    responses(
        (status = 200, description = "The announcement as it now reads", body = PlatformAnnouncementResponse),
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
) -> Result<Response<PlatformAnnouncementResponse>, ApiError> {
    let announcement = state
        .service
        .update_announcement(
            identity,
            AnnouncementId(announcement_id),
            UpdateAnnouncementCommand {
                title: request.title,
                category: request.category,
                important: request.important,
                points: request
                    .points
                    .map(|points| points.into_iter().map(Into::into).collect()),
                action: request.action.map(|action| action.map(Into::into)),
                audience: request.audience.map(Into::into),
                expires_at: request.expires_at,
            },
        )
        .await?;

    Ok(Response::OK(PlatformAnnouncementResponse::at(
        announcement,
        Utc::now(),
    )))
}

#[utoipa::path(
    put,
    path = "/announcements/{announcement_id}/publication",
    summary = "publish or schedule an announcement",
    tag = "platform",
    description = "Without `at`, the announcement goes live now. With a future `at`, it is \
                   scheduled and goes live by itself at that instant. Allowed on a draft and on \
                   a scheduled announcement, which is how a schedule is moved. Requires \
                   operate_fleet.",
    params(PlatformAnnouncementPublicationRoute),
    request_body = PublishAnnouncementRequest,
    responses(
        (status = 200, description = "The live or scheduled announcement", body = PlatformAnnouncementResponse),
        (status = 400, description = "`at` is not in the future, or the end date would come first", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "This needs the operate_fleet right", body = ApiError),
        (status = 404, description = "No such announcement", body = ApiError),
        (status = 409, description = "The announcement is already live or expired", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn publish_announcement_handler(
    PlatformAnnouncementPublicationRoute { announcement_id }: PlatformAnnouncementPublicationRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<PublishAnnouncementRequest>,
) -> Result<Response<PlatformAnnouncementResponse>, ApiError> {
    let announcement = state
        .service
        .publish_announcement(identity, AnnouncementId(announcement_id), request.at)
        .await?;

    Ok(Response::OK(PlatformAnnouncementResponse::at(
        announcement,
        Utc::now(),
    )))
}

#[utoipa::path(
    delete,
    path = "/announcements/{announcement_id}/publication",
    summary = "take an announcement back to draft",
    tag = "platform",
    description = "Cancels a schedule, or hides a live or expired announcement from every user. \
                   What users already read stays recorded, so publishing it again does not make \
                   it unread for them. Requires operate_fleet.",
    params(PlatformAnnouncementPublicationRoute),
    responses(
        (status = 200, description = "The draft", body = PlatformAnnouncementResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "This needs the operate_fleet right", body = ApiError),
        (status = 404, description = "No such announcement", body = ApiError),
        (status = 409, description = "The announcement is a draft", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn unpublish_announcement_handler(
    PlatformAnnouncementPublicationRoute { announcement_id }: PlatformAnnouncementPublicationRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<PlatformAnnouncementResponse>, ApiError> {
    let announcement = state
        .service
        .unpublish_announcement(identity, AnnouncementId(announcement_id))
        .await?;

    Ok(Response::OK(PlatformAnnouncementResponse::at(
        announcement,
        Utc::now(),
    )))
}

#[utoipa::path(
    put,
    path = "/announcements/{announcement_id}/image",
    summary = "set the header image of an announcement",
    tag = "platform",
    description = "The body is the image itself, not a form. PNG, JPEG or WebP, at most 2 MB;                    which of the three is read from its first bytes and the `Content-Type`                    header is ignored. A new upload replaces the image and changes                    `image_path`. Requires operate_fleet.",
    params(PlatformAnnouncementImageRoute),
    request_body(
        content = inline(AnnouncementImageFile),
        content_type = "application/octet-stream",
        description = "The bytes of the image"
    ),
    responses(
        (status = 200, description = "The announcement with its new image", body = PlatformAnnouncementResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "This needs the operate_fleet right", body = ApiError),
        (status = 404, description = "No such announcement", body = ApiError),
        (status = 413, description = "The image weighs more than 2 MB", body = ApiError),
        (status = 415, description = "The image is not a PNG, a JPEG or a WebP", body = ApiError),
        (status = 503, description = "This installation stores no announcement images", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn set_announcement_image_handler(
    PlatformAnnouncementImageRoute { announcement_id }: PlatformAnnouncementImageRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response<PlatformAnnouncementResponse>, ApiError> {
    let bytes = body.map_err(|rejection| {
        let reason = rejection.body_text();

        match rejection.into_response().status() {
            StatusCode::PAYLOAD_TOO_LARGE => ApiError::PayloadTooLarge { reason },
            _ => ApiError::BadRequest { reason },
        }
    })?;

    let announcement = state
        .service
        .set_announcement_image(identity, AnnouncementId(announcement_id), bytes.to_vec())
        .await?;

    Ok(Response::OK(PlatformAnnouncementResponse::at(
        announcement,
        Utc::now(),
    )))
}

#[utoipa::path(
    delete,
    path = "/announcements/{announcement_id}/image",
    summary = "remove the header image of an announcement",
    tag = "platform",
    description = "The announcement goes back to its gradient header. Answers the same on an                    announcement that had no image. Requires operate_fleet.",
    params(PlatformAnnouncementImageRoute),
    responses(
        (status = 200, description = "The announcement without an image", body = PlatformAnnouncementResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "This needs the operate_fleet right", body = ApiError),
        (status = 404, description = "No such announcement", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn remove_announcement_image_handler(
    PlatformAnnouncementImageRoute { announcement_id }: PlatformAnnouncementImageRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<PlatformAnnouncementResponse>, ApiError> {
    let announcement = state
        .service
        .remove_announcement_image(identity, AnnouncementId(announcement_id))
        .await?;

    Ok(Response::OK(PlatformAnnouncementResponse::at(
        announcement,
        Utc::now(),
    )))
}

#[utoipa::path(
    delete,
    path = "/announcements/{announcement_id}",
    summary = "delete an announcement",
    tag = "platform",
    description = "Allowed in any state. A live announcement disappears for every user, and \
                   its reads are deleted with it. Requires operate_fleet.",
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

    fn minimal() -> serde_json::Value {
        json!({
            "title": "t",
            "category": "new",
            "points": [{ "icon": "star", "title": "p", "text": "t" }],
            "audience": { "kind": "everyone" },
        })
    }

    fn with(field: &str, value: serde_json::Value) -> serde_json::Value {
        let mut body = minimal();
        body[field] = value;
        body
    }

    #[test]
    fn a_minimal_announcement_is_not_important_and_has_no_button_or_end() {
        let request: CreateAnnouncementRequest = serde_json::from_value(minimal()).unwrap();

        assert!(!request.important);
        assert!(request.action.is_none());
        assert!(request.expires_at.is_none());
        assert_eq!(request.audience, AnnouncementAudience::Everyone {});
    }

    #[test]
    fn an_absent_field_is_not_a_cleared_one() {
        let absent: UpdateAnnouncementRequest = serde_json::from_value(json!({})).unwrap();
        let cleared: UpdateAnnouncementRequest =
            serde_json::from_value(json!({ "action": null, "expires_at": null })).unwrap();
        let set: UpdateAnnouncementRequest = serde_json::from_value(json!({
            "action": { "label": "Open", "target": { "kind": "page", "page": "deployment.backups" } },
            "expires_at": "2027-01-01T00:00:00Z",
        }))
        .unwrap();

        assert!(absent.action.is_none() && absent.expires_at.is_none());
        assert_eq!(cleared.action, Some(None));
        assert_eq!(cleared.expires_at, Some(None));
        assert!(matches!(set.action, Some(Some(_))));
        assert!(matches!(set.expires_at, Some(Some(_))));
    }

    #[test]
    fn unknown_fields_and_kinds_are_refused() {
        for body in [
            with("body", json!("the v1 field")),
            with("status", json!("published")),
            with("audience", json!({ "kind": "plan", "plan": "business" })),
            with(
                "audience",
                json!({ "kind": "everyone", "organisation_ids": [] }),
            ),
            with("audience", json!({ "kind": "organisations" })),
            with(
                "points",
                json!([{ "icon": "star", "title": "p", "text": "t", "url": "x" }]),
            ),
            with(
                "action",
                json!({ "label": "x", "target": { "kind": "mail", "to": "a@b.c" } }),
            ),
            with(
                "action",
                json!({ "label": "x", "target": { "kind": "url", "page": "a.b" } }),
            ),
        ] {
            assert!(
                serde_json::from_value::<CreateAnnouncementRequest>(body.clone()).is_err(),
                "{body}"
            );
        }
        assert!(
            serde_json::from_value::<UpdateAnnouncementRequest>(json!({ "published_at": null }))
                .is_err()
        );
        assert!(
            serde_json::from_value::<PublishAnnouncementRequest>(json!({ "status": "published" }))
                .is_err()
        );
    }

    #[test]
    fn publishing_now_is_an_empty_object_and_scheduling_names_the_instant() {
        let now: PublishAnnouncementRequest = serde_json::from_value(json!({})).unwrap();
        let later: PublishAnnouncementRequest =
            serde_json::from_value(json!({ "at": "2027-01-01T08:00:00+01:00" })).unwrap();

        assert!(now.at.is_none());
        assert_eq!(
            later.at.map(|at| at.to_rfc3339()),
            Some("2027-01-01T07:00:00+00:00".to_string())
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

        assert!(matches!(result, Err(ApiError::InternalServerError { .. })));
    }
}
