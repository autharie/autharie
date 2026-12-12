use autharie_auth::Identity;
use autharie_core::CoreError;
use autharie_core::dataplane::{
    blueprint::ClusterBlueprint,
    ports::DataPlaneService,
    shape::ClusterShape,
    value_objects::{BuildDataplaneCommand, Region},
};
use autharie_core::organisation::OrganisationId;
use axum::{Extension, Json, extract::State};
use axum_extra::routing::TypedPath;
use serde::Deserialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    errors::ApiError, handlers::dataplanes::get_dataplane::GetDataPlaneResponse,
    response::Response, state::AppState,
};

#[derive(TypedPath)]
#[typed_path("/platform/dataplanes")]
pub struct BuildDataPlaneRoute;

#[derive(Deserialize, ToSchema)]
pub struct BuildDataPlaneRequest {
    /// `launch` is the only blueprint a shared data plane can be built from.
    pub blueprint: String,
    pub region: String,
    /// How many deployments the built plane accepts, whatever room it has.
    pub max_deployments: u32,
    pub shape: Option<ClusterShape>,
    /// Limits the plane to these organisations. Accepted with `launch` only.
    pub organisation_ids: Option<Vec<Uuid>>,
}

#[utoipa::path(
    post,
    path = "/dataplanes",
    summary = "ask the platform to build a shared data plane",
    tag = "platform",
    description = "Records the intent only: a shared data plane in provisioning with the \
                   blueprint set. The cluster worker builds the cluster, gives it its Herald \
                   identity and its capacity, and the first heartbeat makes it active. \
                   Refused when this installation has no platform account to build in. \
                   Requires operate_fleet.",
    request_body = BuildDataPlaneRequest,
    responses(
        (status = 202, description = "The data plane to be built", body = GetDataPlaneResponse),
        (status = 400, description = "The blueprint, the capacity or the shape is not valid", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold operate_fleet", body = ApiError),
        (status = 404, description = "An organisation of the list does not exist", body = ApiError),
        (status = 409, description = "Platform clusters are not configured on this installation, the fleet cap would be passed, or a list of organisations was given for a blueprint that is not shared", body = ApiError),
        (status = 422, description = "The blueprint cannot be built as a shared data plane", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn build_dataplane_handler(
    _: BuildDataPlaneRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<BuildDataPlaneRequest>,
) -> Result<Response<GetDataPlaneResponse>, ApiError> {
    let blueprint = request.blueprint.parse::<ClusterBlueprint>()?;
    let shape = request
        .shape
        .map(|shape| {
            ClusterShape::new(
                shape.node_type,
                shape.min_nodes,
                shape.max_nodes,
                shape.volume_gib,
            )
        })
        .transpose()
        .map_err(CoreError::from)?;

    let dataplane = state
        .service
        .build_dataplane(
            identity,
            BuildDataplaneCommand {
                blueprint,
                region: Region::new(request.region),
                max_deployments: request.max_deployments,
                shape,
                organisation_ids: request
                    .organisation_ids
                    .map(|ids| ids.into_iter().map(OrganisationId).collect()),
            },
        )
        .await?;

    Ok(Response::Accepted(GetDataPlaneResponse { data: dataplane }))
}
