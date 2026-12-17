use autharie_auth::Identity;
use autharie_core::dataplane::{
    cloud_provider::Provider,
    location::{LocationUse, PlatformLocation, PlatformLocationService},
    value_objects::Region,
};
use axum::{
    Extension, Json,
    extract::{State, rejection::JsonRejection},
};
use axum_extra::routing::TypedPath;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath)]
#[typed_path("/platform/locations")]
pub struct LocationsRoute;

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/locations/{provider}/{region}")]
pub struct LocationRoute {
    pub provider: String,
    pub region: String,
}

impl LocationRoute {
    fn provider(&self) -> Result<Provider, ApiError> {
        Provider::parse(&self.provider).ok_or_else(|| ApiError::BadRequest {
            reason: format!("unknown provider '{}'", self.provider),
        })
    }
}

#[derive(Serialize, ToSchema, PartialEq, Debug)]
pub struct LocationView {
    pub provider: Provider,
    #[schema(value_type = String, example = "nl-ams")]
    pub region: Region,
    pub open: bool,
    /// The most built clusters the location may hold at once. Absent means no cap.
    pub max_clusters: Option<u32>,
    pub clusters_in_use: u32,
}

impl From<LocationUse> for LocationView {
    fn from(found: LocationUse) -> Self {
        Self {
            provider: found.location.provider,
            region: found.location.region,
            open: found.location.open,
            max_clusters: found.location.max_clusters,
            clusters_in_use: found.clusters_in_use,
        }
    }
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct LocationsResponse {
    pub data: Vec<LocationView>,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct LocationResponse {
    pub data: LocationView,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SetLocationRequest {
    pub open: bool,
    /// `null` removes the cap.
    pub max_clusters: Option<u32>,
}

#[utoipa::path(
    get,
    path = "/locations",
    summary = "list the locations the platform builds in",
    tag = "platform",
    description = "Every provider and region with whether it is open, its cluster cap and how \
                   many clusters it holds now. Requires view_estate.",
    responses(
        (status = 200, description = "Every location", body = LocationsResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "This needs the view_estate right", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn list_locations_handler(
    _: LocationsRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<LocationsResponse>, ApiError> {
    let found = state.service.list_locations(identity).await?;

    Ok(Response::OK(LocationsResponse {
        data: found.into_iter().map(LocationView::from).collect(),
    }))
}

#[utoipa::path(
    put,
    path = "/locations/{provider}/{region}",
    summary = "open, close or cap a location",
    tag = "platform",
    description = "Creates or replaces the location. Closing it or lowering its cap never \
                   touches clusters already built: it only stops new ones. A cap below the \
                   clusters in use is accepted and leaves the location full. Requires \
                   operate_fleet.",
    params(LocationRoute),
    request_body = SetLocationRequest,
    responses(
        (status = 200, description = "The location as it is now", body = LocationResponse),
        (status = 400, description = "The provider or the body is not valid", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "This needs the operate_fleet right", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn set_location_handler(
    route: LocationRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    request: Result<Json<SetLocationRequest>, JsonRejection>,
) -> Result<Response<LocationResponse>, ApiError> {
    let provider = route.provider()?;
    let Json(request) = request.map_err(|rejection| ApiError::BadRequest {
        reason: rejection.body_text(),
    })?;

    let set = state
        .service
        .set_location(
            identity,
            PlatformLocation {
                provider,
                region: Region::new(route.region),
                open: request.open,
                max_clusters: request.max_clusters,
            },
        )
        .await?;

    Ok(Response::OK(LocationResponse { data: set.into() }))
}

#[utoipa::path(
    delete,
    path = "/locations/{provider}/{region}",
    summary = "remove a location",
    tag = "platform",
    description = "Removes the row. Refused while the location holds a cluster. Requires \
                   operate_fleet.",
    params(LocationRoute),
    responses(
        (status = 204, description = "The location is gone"),
        (status = 400, description = "The provider is not valid", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "This needs the operate_fleet right", body = ApiError),
        (status = 404, description = "No such location", body = ApiError),
        (status = 409, description = "The location still holds clusters", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn remove_location_handler(
    route: LocationRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<()>, ApiError> {
    let provider = route.provider()?;

    state
        .service
        .remove_location(identity, provider, Region::new(route.region))
        .await?;

    Ok(Response::NoContent)
}
