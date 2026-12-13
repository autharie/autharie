use autharie_auth::Identity;
use autharie_core::{
    billing::ports::SubscriptionService, offers::OfferLocation, organisation::OrganisationId,
};
use axum::{Extension, extract::State};
use axum_extra::routing::TypedPath;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{
    errors::ApiError, handlers::platform::offers_catalogue::OfferView, response::Response,
    state::AppState,
};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/billing/offers")]
pub struct OrganisationOffersRoute {
    pub organisation_id: Uuid,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct StockedOfferView {
    #[serde(flatten)]
    pub offer: OfferView,
    /// False while no data plane that serves the offer has room for it.
    pub in_stock: bool,
    /// Where the offer can be placed, and whether there is room there.
    pub locations: Vec<OfferLocation>,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct OrganisationOffersResponse {
    pub data: Vec<StockedOfferView>,
}

#[utoipa::path(
    get,
    path = "/{organisation_id}/billing/offers",
    summary = "list the offers this organisation can create a deployment on",
    tag = "billing",
    description = "The same offers as `GET /offers`, plus the ones a feature flag opens to this \
                   organisation and minus the ones a flag closes to it. Cheapest first. \
                   `in_stock` is false while no data plane that serves the offer has room for it.",
    params(OrganisationOffersRoute),
    responses(
        (status = 200, description = "The offers open to the organisation", body = OrganisationOffersResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not view this organisation's deployments", body = ApiError),
        (status = 404, description = "No such organisation", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn list_organisation_offers_handler(
    OrganisationOffersRoute { organisation_id }: OrganisationOffersRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<OrganisationOffersResponse>, ApiError> {
    let stocked = state
        .service
        .list_stocked_tiers(identity, OrganisationId(organisation_id))
        .await?;

    Ok(Response::OK(OrganisationOffersResponse {
        data: stocked
            .iter()
            .map(|stocked| StockedOfferView {
                offer: OfferView::of(&stocked.tier, None),
                in_stock: stocked.in_stock,
                locations: stocked.locations.clone(),
            })
            .collect(),
    }))
}
