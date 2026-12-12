use autharie_auth::Identity;
use autharie_core::CoreError;
use autharie_core::dataplane::{
    reshape::ReshapeService, shape::ClusterShape, value_objects::DataPlaneId,
};
use axum::{Extension, Json, extract::State};
use axum_extra::routing::TypedPath;
use serde::Deserialize;
use utoipa::IntoParams;

use crate::{
    errors::ApiError, handlers::dataplanes::get_dataplane::GetDataPlaneResponse,
    response::Response, state::AppState,
};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/dataplanes/{dataplane_id}/shape")]
pub struct ReshapeDataPlaneRoute {
    pub dataplane_id: DataPlaneId,
}

#[utoipa::path(
    put,
    path = "/dataplanes/{dataplane_id}/shape",
    summary = "ask the platform to change the shape of a data plane it built",
    tag = "platform",
    description = "Records the intent only: the data plane keeps its shape and carries the new \
                   one as its pending shape until the cluster worker has applied it. A change \
                   of node type builds a new node pool and removes the old one. When the worker \
                   fails, the pending shape is cleared and the reason is kept in \
                   reshape_failure. Requires operate_fleet.",
    params(ReshapeDataPlaneRoute),
    request_body = ClusterShape,
    responses(
        (status = 202, description = "The data plane, with its pending shape", body = GetDataPlaneResponse),
        (status = 400, description = "The shape is not valid or is outside the limits", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold operate_fleet", body = ApiError),
        (status = 404, description = "No such data plane", body = ApiError),
        (status = 409, description = "The data plane cannot be reshaped now, the new shape cannot hold what is placed on it, or the fleet cap would be passed", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn reshape_dataplane_handler(
    ReshapeDataPlaneRoute { dataplane_id }: ReshapeDataPlaneRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(shape): Json<ClusterShape>,
) -> Result<Response<GetDataPlaneResponse>, ApiError> {
    let shape = ClusterShape::new(
        shape.node_type,
        shape.min_nodes,
        shape.max_nodes,
        shape.volume_gib,
    )
    .map_err(CoreError::from)?;

    let dataplane = state
        .service
        .reshape_dataplane(identity, dataplane_id, shape)
        .await?;

    Ok(Response::Accepted(GetDataPlaneResponse { data: dataplane }))
}
