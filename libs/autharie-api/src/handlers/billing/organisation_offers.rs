use autharie_auth::Identity;
use autharie_core::{billing::ports::SubscriptionService, organisation::OrganisationId};
use axum::{Extension, extract::State};
use axum_extra::routing::TypedPath;
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::{
    errors::ApiError,
    handlers::platform::offers_catalogue::{OfferView, OffersResponse},
    response::Response,
    state::AppState,
};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/billing/offers")]
pub struct OrganisationOffersRoute {
    pub organisation_id: Uuid,
}

#[utoipa::path(
    get,
    path = "/{organisation_id}/billing/offers",
    summary = "list the offers this organisation can create a deployment on",
    tag = "billing",
    description = "The same offers as `GET /offers`, plus the ones a feature flag opens to this \
                   organisation and minus the ones a flag closes to it. Cheapest first.",
    params(OrganisationOffersRoute),
    responses(
        (status = 200, description = "The offers open to the organisation", body = OffersResponse),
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
) -> Result<Response<OffersResponse>, ApiError> {
    let tiers = state
        .service
        .list_tiers(identity, OrganisationId(organisation_id))
        .await?;

    Ok(Response::OK(OffersResponse {
        data: tiers.iter().map(|tier| OfferView::of(tier, None)).collect(),
    }))
}
