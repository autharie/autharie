use autharie_auth::Identity;
use autharie_core::{
    CoreError,
    billing::{
        BillingError, BillingUnit, Money, NewOffer, OfferChanges, OfferOverview, OfferVisibility,
        Tier, TierCode, TierLimits,
    },
    dataplane::value_objects::DataPlaneId,
    offers::Offer,
};
use axum::{
    Extension, Json,
    extract::{State, rejection::JsonRejection},
};
use axum_extra::routing::TypedPath;
use serde::{Deserialize, Deserializer, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{
    errors::ApiError, handlers::billing::tiers::CURRENCY, response::Response, state::AppState,
};

#[derive(TypedPath)]
#[typed_path("/platform/offers")]
pub struct OffersRoute;

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/offers/{code}")]
pub struct OfferRoute {
    pub code: String,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct OfferView {
    pub code: String,
    pub name: String,
    pub description: Option<String>,
    /// The monthly price excluding tax, in minor units.
    pub price_minor: i64,
    /// The VAT rate of the offer, in basis points (2000 is 20 %).
    pub vat_rate_bp: u32,
    /// What is charged per `unit`, tax included, in minor units.
    pub price_including_tax_minor: i64,
    /// The same price over an average month, tax included, in minor units.
    pub monthly_price_including_tax_minor: i64,
    #[schema(example = "EUR")]
    pub currency: &'static str,
    pub unit: BillingUnit,
    /// The shared data planes the deployments of this offer run on.
    pub data_plane_ids: Vec<Uuid>,
    /// False while the offer names no data plane: it is then never offered to customers,
    /// whatever its availability says.
    pub valid: bool,
    pub limits: TierLimits,
    pub profile: Offer,
    pub availability: OfferVisibility,
    pub legacy: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscriptions: Option<usize>,
}

impl OfferView {
    pub fn of(tier: &Tier, subscriptions: Option<usize>) -> Self {
        Self {
            code: tier.code.to_string(),
            name: tier.name.clone(),
            description: tier.description.clone(),
            price_minor: tier.entered_price.minor(),
            vat_rate_bp: tier.vat_rate_bp,
            price_including_tax_minor: tier.monthly_price.minor(),
            monthly_price_including_tax_minor: tier.monthly_price.minor(),
            currency: CURRENCY,
            unit: tier.unit,
            data_plane_ids: tier.data_planes.iter().map(|id| id.0).collect(),
            valid: tier.is_valid(),
            limits: tier.limits,
            profile: tier.offer,
            availability: tier.availability,
            legacy: tier.legacy,
            subscriptions,
        }
    }
}

impl From<OfferOverview> for OfferView {
    fn from(overview: OfferOverview) -> Self {
        Self::of(&overview.tier, Some(overview.subscriptions))
    }
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct OffersResponse {
    pub data: Vec<OfferView>,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct OfferResponse {
    pub data: OfferView,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateOfferRequest {
    #[schema(example = "pro-2026")]
    pub code: String,
    pub name: String,
    pub description: Option<String>,
    /// The monthly price excluding tax, in minor units.
    pub price_minor: i64,
    /// The VAT rate in basis points (2000 is 20 %). Defaults to `BILLING_VAT_PERCENT`.
    pub vat_rate_bp: Option<u32>,
    /// What the price is counted on. Defaults to `per_deployment_month`.
    pub unit: Option<BillingUnit>,
    /// The shared data planes its deployments run on. An offer needs at least one to be
    /// `available`.
    pub data_plane_ids: Option<Vec<Uuid>>,
    /// Defaults to no limit on every kind.
    pub limits: Option<TierLimits>,
    /// The sizing profile, `free` when absent. Fixed once the offer exists.
    pub profile: Option<Offer>,
    /// Defaults to `available` when the offer names a data plane, and to `hidden` when it
    /// does not: an offer without a data plane cannot be offered.
    pub availability: Option<OfferVisibility>,
}

fn double_option<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateOfferRequest {
    pub name: Option<String>,
    /// Absent leaves the description, `null` clears it.
    #[serde(default, deserialize_with = "double_option")]
    #[schema(value_type = Option<String>, nullable)]
    pub description: Option<Option<String>>,
    pub price_minor: Option<i64>,
    /// The VAT rate in basis points. The price including tax is recomputed.
    pub vat_rate_bp: Option<u32>,
    /// Replaces the data planes of the offer; an empty list removes them all.
    pub data_plane_ids: Option<Vec<Uuid>>,
    /// Replaces every limit at once.
    pub limits: Option<TierLimits>,
    pub availability: Option<OfferVisibility>,
}

fn refused(rejection: JsonRejection) -> ApiError {
    ApiError::BadRequest {
        reason: rejection.body_text(),
    }
}

fn billing_off() -> CoreError {
    CoreError::Billing(BillingError::NotConfigured)
}

fn code_of(raw: &str) -> Result<TierCode, CoreError> {
    TierCode::parse(raw).map_err(|_| {
        BillingError::InvalidOffer {
            field: "code",
            reason: "must be lowercase letters and digits in dash-separated groups",
        }
        .into()
    })
}

fn known_code(raw: &str) -> Result<TierCode, CoreError> {
    TierCode::parse(raw).map_err(|_| {
        BillingError::OfferNotFound {
            code: raw.to_string(),
        }
        .into()
    })
}

#[utoipa::path(
    get,
    path = "/offers",
    summary = "list every offer",
    tag = "platform",
    description = "Every offer, the legacy ones included, with the number of live subscriptions \
                   on each.",
    responses(
        (status = 200, description = "Every offer", body = OffersResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "This needs the view_estate right", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn list_platform_offers_handler(
    _: OffersRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<OffersResponse>, ApiError> {
    let offers = state.service.list_catalogue_offers(identity).await?;

    Ok(Response::OK(OffersResponse {
        data: offers.into_iter().map(OfferView::from).collect(),
    }))
}

#[utoipa::path(
    post,
    path = "/offers",
    summary = "create an offer",
    tag = "platform",
    description = "Creates the offer and its entry in the payment catalogue. Nothing is created \
                   when the catalogue refuses.",
    request_body = CreateOfferRequest,
    responses(
        (status = 201, description = "The offer was created", body = OfferResponse),
        (status = 400, description = "A field is malformed; the message names it", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "This needs the operate_fleet right", body = ApiError),
        (status = 409, description = "An offer already has this code", body = ApiError),
        (status = 502, description = "The payment provider failed", body = ApiError),
        (status = 503, description = "Billing is not enabled on this installation", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn create_offer_handler(
    _: OffersRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    request: Result<Json<CreateOfferRequest>, JsonRejection>,
) -> Result<Response<OfferResponse>, ApiError> {
    let runtime = state.billing.as_deref().ok_or_else(billing_off)?;
    let Json(request) = request.map_err(refused)?;

    let has_planes = request
        .data_plane_ids
        .as_ref()
        .is_some_and(|ids| !ids.is_empty());
    let offer = NewOffer {
        code: code_of(&request.code)?,
        name: request.name,
        description: request.description,
        price: Money::from_minor(request.price_minor),
        vat_rate_bp: request.vat_rate_bp.unwrap_or(runtime.vat_rate_bp),
        unit: request.unit.unwrap_or(BillingUnit::PerDeploymentMonth),
        data_planes: request
            .data_plane_ids
            .unwrap_or_default()
            .into_iter()
            .map(DataPlaneId)
            .collect(),
        limits: request.limits.unwrap_or_default(),
        profile: request.profile.unwrap_or(Offer::Free),
        availability: request.availability.unwrap_or(if has_planes {
            OfferVisibility::Available
        } else {
            OfferVisibility::Hidden
        }),
    };

    let tier = state
        .service
        .create_catalogue_offer(identity, offer, &runtime.provider)
        .await?;

    Ok(Response::Created(OfferResponse {
        data: OfferView::of(&tier, Some(0)),
    }))
}

#[utoipa::path(
    put,
    path = "/offers/{code}",
    summary = "change an offer",
    tag = "platform",
    description = "Only the fields sent change. The code, the profile and the unit are fixed. \
                   `limits` replaces every limit. A new price applies to new subscriptions only.",
    params(OfferRoute),
    request_body = UpdateOfferRequest,
    responses(
        (status = 200, description = "The offer as it is now", body = OfferResponse),
        (status = 400, description = "A field is malformed or not changeable; the message names it", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "This needs the operate_fleet right", body = ApiError),
        (status = 404, description = "No such offer", body = ApiError),
        (status = 409, description = "A legacy offer cannot be changed", body = ApiError),
        (status = 502, description = "The payment provider failed", body = ApiError),
        (status = 503, description = "Billing is not enabled on this installation", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn update_offer_handler(
    OfferRoute { code }: OfferRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    request: Result<Json<UpdateOfferRequest>, JsonRejection>,
) -> Result<Response<OfferResponse>, ApiError> {
    let runtime = state.billing.as_deref().ok_or_else(billing_off)?;
    let Json(request) = request.map_err(refused)?;

    let changes = OfferChanges {
        name: request.name,
        description: request.description,
        price: request.price_minor.map(Money::from_minor),
        vat_rate_bp: request.vat_rate_bp,
        data_planes: request
            .data_plane_ids
            .map(|ids| ids.into_iter().map(DataPlaneId).collect()),
        limits: request.limits,
        availability: request.availability,
    };

    let tier = state
        .service
        .update_catalogue_offer(identity, known_code(&code)?, changes, &runtime.provider)
        .await?;

    Ok(Response::OK(OfferResponse {
        data: OfferView::of(&tier, None),
    }))
}

#[utoipa::path(
    delete,
    path = "/offers/{code}",
    summary = "delete an offer",
    tag = "platform",
    description = "Archives the offer in the payment catalogue, then removes it. Refused while \
                   any open subscription uses it, and the message says how many.",
    params(OfferRoute),
    responses(
        (status = 204, description = "The offer is gone"),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "This needs the operate_fleet right", body = ApiError),
        (status = 404, description = "No such offer", body = ApiError),
        (status = 409, description = "Subscriptions still use the offer, or it is a legacy offer", body = ApiError),
        (status = 502, description = "The payment provider failed", body = ApiError),
        (status = 503, description = "Billing is not enabled on this installation", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn delete_offer_handler(
    OfferRoute { code }: OfferRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<()>, ApiError> {
    let runtime = state.billing.as_deref().ok_or_else(billing_off)?;

    state
        .service
        .delete_catalogue_offer(identity, known_code(&code)?, &runtime.provider)
        .await?;

    Ok(Response::NoContent)
}
