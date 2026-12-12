use autharie_auth::Identity;
use autharie_core::dataplane::{
    shape::ShapeOptions, shape_options::ShapeOptionsService, value_objects::Region,
};
use axum::{
    Extension,
    extract::{Query, State},
};
use axum_extra::routing::TypedPath;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath)]
#[typed_path("/platform/dataplanes/shape-options")]
pub struct ShapeOptionsRoute;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ShapeOptionsQuery {
    pub region: String,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct ShapeOptionsResponse {
    pub data: ShapeOptions,
}

#[utoipa::path(
    get,
    path = "/dataplanes/shape-options",
    summary = "what shape a platform cluster may be given",
    tag = "platform",
    description = "The limits set by the installation, the Launch and Starter defaults, the \
                   allowed node types with their resources and monthly price in the region, \
                   the most nodes all platform clusters may reach together and how many are \
                   in use. The prices cover the nodes only. Requires view_estate.",
    params(ShapeOptionsQuery),
    responses(
        (status = 200, description = "The shapes a platform cluster may take", body = ShapeOptionsResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "This needs the view_estate right", body = ApiError),
        (status = 409, description = "Platform clusters are not configured on this installation", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn shape_options_handler(
    _: ShapeOptionsRoute,
    Query(query): Query<ShapeOptionsQuery>,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<ShapeOptionsResponse>, ApiError> {
    let options = state
        .service
        .shape_options(identity, Region::new(query.region))
        .await?;

    Ok(Response::OK(ShapeOptionsResponse { data: options }))
}
