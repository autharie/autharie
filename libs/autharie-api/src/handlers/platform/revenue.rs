use autharie_auth::Identity;
use autharie_core::{
    CoreError,
    organisation::OrganisationId,
    revenue::{OrganisationRevenue, Revenue, RevenueWindow, ports::RevenueService},
};
use axum::{
    Extension,
    extract::{Query, State},
};
use axum_extra::routing::TypedPath;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath)]
#[typed_path("/platform/revenue")]
pub struct RevenueRoute;

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/organisations/{organisation_id}/revenue")]
pub struct OrganisationRevenueRoute {
    pub organisation_id: Uuid,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RevenueQuery {
    /// Window length in days: 30 (default), 90 or 365.
    #[param(value_type = Option<u32>, example = 30)]
    days: Option<u32>,
}

impl RevenueQuery {
    fn window(&self) -> Result<RevenueWindow, CoreError> {
        match self.days {
            None => Ok(RevenueWindow::DEFAULT),
            Some(days) => Ok(RevenueWindow::try_from(days)?),
        }
    }
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct RevenueResponse {
    pub data: Revenue,
}

#[utoipa::path(
    get,
    path = "/revenue",
    summary = "read the platform revenue figures",
    tag = "platform",
    description = "Monthly and annual recurring revenue, paying customers and average revenue \
                   per account at the time of the request and at the start of the window, the \
                   revenue of every offer, one point per day of the window, the movement of the \
                   recurring revenue (new, expansion, contraction, churn) and the 20 latest \
                   events. Amounts are integer euro cents. Requires view_estate.",
    params(RevenueQuery),
    responses(
        (status = 200, description = "The figures", body = RevenueResponse),
        (status = 400, description = "days is not 30, 90 or 365", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold view_estate", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn platform_revenue_handler(
    _: RevenueRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Query(query): Query<RevenueQuery>,
) -> Result<Response<RevenueResponse>, ApiError> {
    let window = query.window()?;

    let revenue = state.service.platform_revenue(identity, window).await?;

    Ok(Response::OK(RevenueResponse { data: revenue }))
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct OrganisationRevenueResponse {
    pub data: OrganisationRevenue,
}

#[utoipa::path(
    get,
    path = "/organisations/{organisation_id}/revenue",
    summary = "read the financial report of one organisation",
    tag = "platform",
    description = "Monthly and annual recurring revenue of the organisation, since when it \
                   pays, what was collected, what is unpaid and what is pending, every \
                   statement (newest period first) and every paid subscription (newest start \
                   first). Only subscriptions whose deployment ran count towards the recurring \
                   revenue. A deleted organisation still gets its report. Amounts are integer \
                   euro cents. Requires view_estate.",
    params(OrganisationRevenueRoute),
    responses(
        (status = 200, description = "The report", body = OrganisationRevenueResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold view_estate", body = ApiError),
        (status = 404, description = "No such organisation", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn platform_organisation_revenue_handler(
    OrganisationRevenueRoute { organisation_id }: OrganisationRevenueRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<OrganisationRevenueResponse>, ApiError> {
    let revenue = state
        .service
        .organisation_revenue(identity, OrganisationId(organisation_id))
        .await?;

    Ok(Response::OK(OrganisationRevenueResponse { data: revenue }))
}

#[cfg(test)]
mod tests {
    use axum::response::IntoResponse;

    use super::*;
    use crate::test_helpers::{app_state, user_identity};

    async fn call(days: Option<u32>) -> Result<Response<RevenueResponse>, ApiError> {
        platform_revenue_handler(
            RevenueRoute,
            State(app_state()),
            Extension(user_identity("operator-1")),
            Query(RevenueQuery { days }),
        )
        .await
    }

    #[tokio::test]
    async fn spec_platform_revenue_1_a_days_other_than_30_90_365_is_a_bad_request() {
        for days in [0, 1, 7, 31, 45, 366, 1000] {
            let refused = call(Some(days)).await.err().expect("a refusal");

            assert_eq!(
                refused.into_response().status(),
                axum::http::StatusCode::BAD_REQUEST,
                "{days}"
            );
        }
    }

    #[tokio::test]
    async fn spec_platform_revenue_1_the_accepted_windows_reach_the_service() {
        for days in [None, Some(30), Some(90), Some(365)] {
            assert!(matches!(
                call(days).await,
                Err(ApiError::InternalServerError { .. })
            ));
        }
    }

    #[tokio::test]
    async fn spec_organisation_revenue_11_the_organisation_reaches_the_service() {
        let result = platform_organisation_revenue_handler(
            OrganisationRevenueRoute {
                organisation_id: Uuid::new_v4(),
            },
            State(app_state()),
            Extension(user_identity("operator-1")),
        )
        .await;

        assert!(matches!(result, Err(ApiError::InternalServerError { .. })));
    }

    #[test]
    fn spec_platform_revenue_1_a_missing_right_is_a_403() {
        let refused = ApiError::from(CoreError::MissingPlatformRight {
            right: "view_estate".to_string(),
        });

        assert_eq!(
            refused.into_response().status(),
            axum::http::StatusCode::FORBIDDEN
        );
    }
}
