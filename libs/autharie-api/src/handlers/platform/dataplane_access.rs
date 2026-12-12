use autharie_auth::Identity;
use autharie_core::dataplane::{
    access::{DataPlaneAccess, DataPlaneAccessService, HostedOrganisation, OrganisationSummary},
    value_objects::DataPlaneId,
};
use autharie_core::organisation::OrganisationId;
use axum::{Extension, Json, extract::State};
use axum_extra::routing::TypedPath;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/dataplanes/{dataplane_id}/organisations")]
pub struct DataPlaneAccessRoute {
    pub dataplane_id: DataPlaneId,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct DataPlaneAccessResponse {
    pub allowed: Vec<OrganisationSummary>,
    pub hosted_outside: Vec<HostedOrganisation>,
}

impl From<DataPlaneAccess> for DataPlaneAccessResponse {
    fn from(access: DataPlaneAccess) -> Self {
        Self {
            allowed: access.allowed,
            hosted_outside: access.hosted_outside,
        }
    }
}

#[derive(Deserialize, ToSchema)]
pub struct SetAllowedOrganisationsRequest {
    pub organisation_ids: Vec<Uuid>,
}

#[utoipa::path(
    get,
    path = "/dataplanes/{dataplane_id}/organisations",
    summary = "read the organisations a shared data plane accepts",
    tag = "platform",
    description = "The allowed organisations of the data plane, and the organisations that \
                   still host deployments on it without being allowed. An empty list of \
                   allowed organisations means the plane is open to every organisation the \
                   offer lets in. Requires view_estate.",
    params(DataPlaneAccessRoute),
    responses(
        (status = 200, description = "The access of the data plane", body = DataPlaneAccessResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold view_estate", body = ApiError),
        (status = 404, description = "No such data plane", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn get_dataplane_access_handler(
    DataPlaneAccessRoute { dataplane_id }: DataPlaneAccessRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<DataPlaneAccessResponse>, ApiError> {
    let access = state.service.get_access(identity, dataplane_id).await?;

    Ok(Response::OK(access.into()))
}

#[utoipa::path(
    put,
    path = "/dataplanes/{dataplane_id}/organisations",
    summary = "limit a shared data plane to a list of organisations",
    tag = "platform",
    description = "Replaces the allowed organisations. An empty list opens the plane to every \
                   organisation the offer lets in. Removing an organisation keeps its existing \
                   deployments on the plane and refuses its new ones. Requires operate_fleet.",
    params(DataPlaneAccessRoute),
    request_body = SetAllowedOrganisationsRequest,
    responses(
        (status = 200, description = "The access of the data plane", body = DataPlaneAccessResponse),
        (status = 400, description = "More than 100 organisations", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold operate_fleet", body = ApiError),
        (status = 404, description = "No such data plane or organisation", body = ApiError),
        (status = 409, description = "The data plane is not shared", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn set_dataplane_access_handler(
    DataPlaneAccessRoute { dataplane_id }: DataPlaneAccessRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<SetAllowedOrganisationsRequest>,
) -> Result<Response<DataPlaneAccessResponse>, ApiError> {
    let access = state
        .service
        .set_allowed_organisations(
            identity,
            dataplane_id,
            request
                .organisation_ids
                .into_iter()
                .map(OrganisationId)
                .collect(),
        )
        .await?;

    Ok(Response::OK(access.into()))
}
