use autharie_auth::Identity;
use autharie_core::{
    billing::{BillingCadence, BillingPeriod, CadenceSchedule},
    organisation::OrganisationId,
    platform::ports::TenantBillingCadenceService,
};
use axum::{Extension, Json, extract::State};
use axum_extra::routing::TypedPath;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/organisations/{organisation_id}/billing-cadence")]
pub struct TenantBillingCadenceRoute {
    pub organisation_id: Uuid,
}

#[derive(Deserialize, ToSchema)]
pub struct SetBillingCadenceRequest {
    /// `monthly` or `hourly`.
    pub cadence: String,
}

#[derive(Serialize, ToSchema, PartialEq, Debug)]
pub struct PendingCadence {
    pub cadence: BillingCadence,
    pub from: BillingPeriod,
}

#[derive(Serialize, ToSchema, PartialEq, Debug)]
pub struct BillingCadenceResponse {
    pub current: BillingCadence,
    pub next: Option<PendingCadence>,
}

impl From<CadenceSchedule> for BillingCadenceResponse {
    fn from(schedule: CadenceSchedule) -> Self {
        Self {
            current: schedule.current,
            next: schedule
                .next
                .map(|(cadence, from)| PendingCadence { cadence, from }),
        }
    }
}

#[utoipa::path(
    get,
    path = "/organisations/{organisation_id}/billing-cadence",
    summary = "read how an organisation is billed",
    tag = "platform",
    description = "The cadence in force this month, and the switch that takes effect from the \
                   first day of a later month, if one is pending.",
    params(TenantBillingCadenceRoute),
    responses(
        (status = 200, description = "The cadence in force and the pending switch", body = BillingCadenceResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "Acting on a tenant is a separate right", body = ApiError),
        (status = 404, description = "No such organisation", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn get_tenant_billing_cadence_handler(
    TenantBillingCadenceRoute { organisation_id }: TenantBillingCadenceRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<BillingCadenceResponse>, ApiError> {
    let schedule = state
        .service
        .tenant_billing_cadence(identity, OrganisationId(organisation_id), Utc::now())
        .await?;

    Ok(Response::OK(schedule.into()))
}

#[utoipa::path(
    put,
    path = "/organisations/{organisation_id}/billing-cadence",
    summary = "switch how an organisation is billed",
    tag = "platform",
    description = "The switch applies from the first day of the next month: the month in \
                   progress keeps its cadence. Setting the cadence already in force removes a \
                   pending switch.",
    params(TenantBillingCadenceRoute),
    request_body = SetBillingCadenceRequest,
    responses(
        (status = 200, description = "The cadence in force and the pending switch", body = BillingCadenceResponse),
        (status = 400, description = "No such cadence", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "Acting on a tenant is a separate right", body = ApiError),
        (status = 404, description = "No such organisation", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn set_tenant_billing_cadence_handler(
    TenantBillingCadenceRoute { organisation_id }: TenantBillingCadenceRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<SetBillingCadenceRequest>,
) -> Result<Response<BillingCadenceResponse>, ApiError> {
    let cadence =
        request
            .cadence
            .parse::<BillingCadence>()
            .map_err(|error| ApiError::BadRequest {
                reason: error.to_string(),
            })?;

    let schedule = state
        .service
        .set_tenant_billing_cadence(
            identity,
            OrganisationId(organisation_id),
            cadence,
            Utc::now(),
        )
        .await?;

    Ok(Response::OK(schedule.into()))
}
