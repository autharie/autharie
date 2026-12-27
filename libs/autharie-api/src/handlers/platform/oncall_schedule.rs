use autharie_auth::Identity;
use autharie_core::oncall::{
    links::{ChatUserId, OperatorSubject},
    schedule::{
        Handover, OnCallNow, OverrideId, OverrideView, PersonRef, Role, Rotation, RotationView,
        ScheduleView, ShiftDays, SwapId, SwapView, service::OverrideRequest,
    },
};
use axum::{
    Extension, Json,
    extract::{Query, State},
};
use axum_extra::routing::TypedPath;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::Deserialize;
use std::str::FromStr;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

const DEFAULT_WINDOW_WEEKS: i64 = 4;

#[derive(TypedPath)]
#[typed_path("/platform/oncall/now")]
pub struct OncallNowRoute;

#[derive(TypedPath)]
#[typed_path("/platform/oncall/schedule")]
pub struct OncallScheduleRoute;

#[derive(TypedPath)]
#[typed_path("/platform/oncall/rotation")]
pub struct OncallRotationRoute;

#[derive(TypedPath)]
#[typed_path("/platform/oncall/overrides")]
pub struct OncallOverridesRoute;

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/oncall/overrides/{override_id}")]
pub struct OncallOverrideRoute {
    pub override_id: Uuid,
}

#[derive(TypedPath)]
#[typed_path("/platform/oncall/swaps")]
pub struct OncallSwapsRoute;

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/oncall/swaps/{swap_id}/accept")]
pub struct OncallSwapAcceptRoute {
    pub swap_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/oncall/swaps/{swap_id}/refuse")]
pub struct OncallSwapRefuseRoute {
    pub swap_id: Uuid,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OncallScheduleQuery {
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
}

/// Names a person by operator subject or by linked Discord account, one of
/// the two.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PersonRefRequest {
    subject: Option<String>,
    discord_user_id: Option<String>,
}

impl TryFrom<PersonRefRequest> for PersonRef {
    type Error = ApiError;

    fn try_from(request: PersonRefRequest) -> Result<Self, Self::Error> {
        match (request.subject, request.discord_user_id) {
            (Some(subject), None) => {
                Ok(Self::Subject(OperatorSubject::from_str(subject.as_str())?))
            }
            (None, Some(user)) => Ok(Self::Discord(ChatUserId::from_str(user.as_str())?)),
            _ => Err(ApiError::BadRequest {
                reason: "a person is named by exactly one of subject and discord_user_id"
                    .to_string(),
            }),
        }
    }
}

#[derive(Deserialize, ToSchema)]
pub struct HandoverRequest {
    #[schema(example = "monday")]
    weekday: String,
    #[schema(example = "10:00")]
    time: String,
    #[schema(example = "Europe/Paris")]
    timezone: String,
}

#[derive(Deserialize, ToSchema)]
pub struct SaveRotationRequest {
    members: Vec<String>,
    shift_days: u8,
    handover: HandoverRequest,
    starts_on: NaiveDate,
}

impl TryFrom<SaveRotationRequest> for Rotation {
    type Error = ApiError;

    fn try_from(request: SaveRotationRequest) -> Result<Self, Self::Error> {
        let members = request
            .members
            .iter()
            .map(|raw| OperatorSubject::from_str(raw.as_str()))
            .collect::<Result<Vec<_>, _>>()?;
        let handover = Handover::parse(
            &request.handover.weekday,
            &request.handover.time,
            &request.handover.timezone,
        )?;
        Ok(Rotation::new(
            members,
            ShiftDays::try_from(request.shift_days)?,
            handover,
            request.starts_on,
        )?)
    }
}

#[derive(Deserialize, ToSchema)]
pub struct CreateOverrideRequest {
    #[schema(value_type = Role)]
    role: String,
    person: PersonRefRequest,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    reason: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct RequestSwapRequest {
    #[schema(value_type = Role)]
    role: String,
    shift_starts_at: DateTime<Utc>,
    target: PersonRefRequest,
}

#[utoipa::path(
    get,
    path = "/oncall/now",
    summary = "who is on call now",
    tag = "platform",
    description = "The primary and the secondary now, with their Discord ids when linked, and \
                   when the shift ends. Requires view_estate, or the on-call bot.",
    responses(
        (status = 200, description = "Who is on call", body = OnCallNow),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold view_estate", body = ApiError),
        (status = 404, description = "No rotation is saved", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn get_oncall_now_handler(
    _: OncallNowRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<OnCallNow>, ApiError> {
    let current = state.service.oncall_now(identity, Utc::now()).await?;

    Ok(Response::OK(current))
}

#[utoipa::path(
    get,
    path = "/oncall/schedule",
    summary = "the on-call schedule",
    tag = "platform",
    description = "Who is primary and secondary over a window of at most 8 weeks, from now to \
                   four weeks ahead by default. Requires view_estate, or the on-call bot.",
    params(OncallScheduleQuery),
    responses(
        (status = 200, description = "The schedule", body = ScheduleView),
        (status = 400, description = "The window is empty or longer than 8 weeks", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold view_estate", body = ApiError),
        (status = 404, description = "No rotation is saved", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn get_oncall_schedule_handler(
    _: OncallScheduleRoute,
    Query(query): Query<OncallScheduleQuery>,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<ScheduleView>, ApiError> {
    let from = query.from.unwrap_or_else(Utc::now);
    let to = query
        .to
        .unwrap_or_else(|| from + Duration::weeks(DEFAULT_WINDOW_WEEKS));

    let view = state.service.oncall_schedule(identity, from, to).await?;

    Ok(Response::OK(view))
}

#[utoipa::path(
    get,
    path = "/oncall/rotation",
    summary = "read the rotation",
    tag = "platform",
    description = "Requires view_estate, or the on-call bot.",
    responses(
        (status = 200, description = "The rotation", body = RotationView),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold view_estate", body = ApiError),
        (status = 404, description = "No rotation is saved", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn get_oncall_rotation_handler(
    _: OncallRotationRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<RotationView>, ApiError> {
    let view = state.service.oncall_rotation(identity).await?;

    Ok(Response::OK(view))
}

#[utoipa::path(
    put,
    path = "/oncall/rotation",
    summary = "save the rotation",
    tag = "platform",
    description = "Replaces the rotation. At least one member, at most 20, none twice. \
                   Refused when it would make one person primary and secondary at once during \
                   an override. Requires operate_fleet, and is not open to the on-call bot.",
    request_body = SaveRotationRequest,
    responses(
        (status = 200, description = "The saved rotation", body = RotationView),
        (status = 400, description = "Invalid members, shift length, handover or start", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold operate_fleet", body = ApiError),
        (status = 409, description = "An override would put one person in both roles", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn put_oncall_rotation_handler(
    _: OncallRotationRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<SaveRotationRequest>,
) -> Result<Response<RotationView>, ApiError> {
    let rotation = Rotation::try_from(request)?;

    let view = state
        .service
        .save_oncall_rotation(identity, rotation, Utc::now())
        .await?;

    Ok(Response::OK(view))
}

#[utoipa::path(
    post,
    path = "/oncall/overrides",
    summary = "replace someone on call for a period",
    tag = "platform",
    description = "During the period the person replaces the rotation's for that role. At most \
                   8 weeks. Refused when it overlaps another override of the same role, or \
                   when one person would be primary and secondary at once. Requires \
                   operate_fleet.",
    request_body = CreateOverrideRequest,
    responses(
        (status = 201, description = "The override", body = OverrideView),
        (status = 400, description = "Invalid role, person or period", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold operate_fleet", body = ApiError),
        (status = 404, description = "No rotation, or no operator linked to that Discord account", body = ApiError),
        (status = 409, description = "The override overlaps another or doubles a person", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn create_oncall_override_handler(
    _: OncallOverridesRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<CreateOverrideRequest>,
) -> Result<Response<OverrideView>, ApiError> {
    let command = OverrideRequest {
        role: Role::from_str(request.role.as_str())?,
        person: PersonRef::try_from(request.person)?,
        starts_at: request.starts_at,
        ends_at: request.ends_at,
        reason: request.reason,
    };

    let view = state
        .service
        .create_oncall_override(identity, command, Utc::now())
        .await?;

    Ok(Response::Created(view))
}

#[utoipa::path(
    delete,
    path = "/oncall/overrides/{override_id}",
    summary = "delete an override",
    tag = "platform",
    description = "Refused when the rotation alone would put one person in both roles. \
                   Requires operate_fleet.",
    params(OncallOverrideRoute),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold operate_fleet", body = ApiError),
        (status = 404, description = "No such override", body = ApiError),
        (status = 409, description = "Deleting it would put one person in both roles", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn delete_oncall_override_handler(
    OncallOverrideRoute { override_id }: OncallOverrideRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<()>, ApiError> {
    state
        .service
        .delete_oncall_override(identity, OverrideId(override_id), Utc::now())
        .await?;

    Ok(Response::NoContent)
}

#[utoipa::path(
    post,
    path = "/oncall/swaps",
    summary = "ask someone to take a shift",
    tag = "platform",
    description = "The caller must hold that role in the shift, which has not started. The \
                   person asked accepts or refuses. Requires operate_fleet.",
    request_body = RequestSwapRequest,
    responses(
        (status = 201, description = "The swap, with the actions it offers", body = SwapView),
        (status = 400, description = "Invalid role, person or shift", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold operate_fleet", body = ApiError),
        (status = 404, description = "No rotation, or no operator linked to that Discord account", body = ApiError),
        (status = 409, description = "The caller does not hold that role in that shift, or it has started", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn request_oncall_swap_handler(
    _: OncallSwapsRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<RequestSwapRequest>,
) -> Result<Response<SwapView>, ApiError> {
    let role = Role::from_str(request.role.as_str())?;
    let target = PersonRef::try_from(request.target)?;

    let view = state
        .service
        .request_oncall_swap(identity, role, request.shift_starts_at, target, Utc::now())
        .await?;

    Ok(Response::Created(view))
}

#[utoipa::path(
    post,
    path = "/oncall/swaps/{swap_id}/accept",
    summary = "accept a swap",
    tag = "platform",
    description = "Only the person asked. The shift becomes theirs, through an override. \
                   Requires operate_fleet.",
    params(OncallSwapAcceptRoute),
    responses(
        (status = 200, description = "The swap, accepted", body = SwapView),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller is not the person asked", body = ApiError),
        (status = 404, description = "No such swap", body = ApiError),
        (status = 409, description = "The swap is decided, expired, or no longer possible", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn accept_oncall_swap_handler(
    OncallSwapAcceptRoute { swap_id }: OncallSwapAcceptRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<SwapView>, ApiError> {
    let view = state
        .service
        .accept_oncall_swap(identity, SwapId(swap_id), Utc::now())
        .await?;

    Ok(Response::OK(view))
}

#[utoipa::path(
    post,
    path = "/oncall/swaps/{swap_id}/refuse",
    summary = "refuse a swap",
    tag = "platform",
    description = "Only the person asked. Requires operate_fleet.",
    params(OncallSwapRefuseRoute),
    responses(
        (status = 200, description = "The swap, refused", body = SwapView),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller is not the person asked", body = ApiError),
        (status = 404, description = "No such swap", body = ApiError),
        (status = 409, description = "The swap is decided or expired", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn refuse_oncall_swap_handler(
    OncallSwapRefuseRoute { swap_id }: OncallSwapRefuseRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<SwapView>, ApiError> {
    let view = state
        .service
        .refuse_oncall_swap(identity, SwapId(swap_id), Utc::now())
        .await?;

    Ok(Response::OK(view))
}
