use autharie_auth::Identity;
use autharie_core::{
    custom_domains::{CustomDomainId, CustomDomainView, ports::CustomDomainService},
    deployments::DeploymentId,
    organisation::OrganisationId,
};
use axum::{Extension, Json, extract::State};
use axum_extra::routing::TypedPath;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/deployments/{deployment_id}/domains")]
pub struct DomainsRoute {
    pub organisation_id: Uuid,
    pub deployment_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/deployments/{deployment_id}/domains/{domain_id}")]
pub struct DomainRoute {
    pub organisation_id: Uuid,
    pub deployment_id: Uuid,
    pub domain_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path(
    "/organisations/{organisation_id}/deployments/{deployment_id}/domains/{domain_id}/verify"
)]
pub struct VerifyDomainRoute {
    pub organisation_id: Uuid,
    pub deployment_id: Uuid,
    pub domain_id: Uuid,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AddDomainRequest {
    #[schema(example = "auth.example.com")]
    pub name: String,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct DomainsResponse {
    pub data: Vec<CustomDomainView>,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct DomainResponse {
    pub data: CustomDomainView,
}

#[utoipa::path(
    get,
    path = "/{organisation_id}/deployments/{deployment_id}/domains",
    summary = "list the custom domains of a deployment",
    tag = "domains",
    description = "Oldest first. Each domain carries the two DNS records its owner must publish. Needs the permission to view the deployment's email provider.",
    params(DomainsRoute),
    responses(
        (status = 200, description = "The custom domains", body = DomainsResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not view this deployment", body = ApiError),
        (status = 404, description = "No such deployment", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn list_domains_handler(
    DomainsRoute {
        organisation_id,
        deployment_id,
    }: DomainsRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<DomainsResponse>, ApiError> {
    let data = state
        .service
        .list_domains(
            identity,
            OrganisationId(organisation_id),
            DeploymentId(deployment_id),
        )
        .await?;

    Ok(Response::OK(DomainsResponse { data }))
}

#[utoipa::path(
    post,
    path = "/{organisation_id}/deployments/{deployment_id}/domains",
    summary = "add a custom domain to a deployment",
    tag = "domains",
    description = "`name` is trimmed, lowercased and loses a trailing dot. It is a hostname of at least two labels, with no wildcard and no IP address, and is not the platform zone or under it. A name is unique across the platform, and a deployment holds at most 10. The domain starts `pending`: publish the two records, then verify. Needs the permission to change the deployment's email provider.",
    params(DomainsRoute),
    request_body = AddDomainRequest,
    responses(
        (status = 201, description = "The domain was added", body = DomainResponse),
        (status = 400, description = "The name is not valid", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not change this deployment", body = ApiError),
        (status = 404, description = "No such deployment", body = ApiError),
        (status = 409, description = "The name is taken, the deployment holds 10 domains, or the platform has no DNS zone", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn add_domain_handler(
    DomainsRoute {
        organisation_id,
        deployment_id,
    }: DomainsRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(body): Json<AddDomainRequest>,
) -> Result<Response<DomainResponse>, ApiError> {
    let data = state
        .service
        .add_domain(
            identity,
            OrganisationId(organisation_id),
            DeploymentId(deployment_id),
            body.name,
        )
        .await?;

    Ok(Response::Created(DomainResponse { data }))
}

#[utoipa::path(
    post,
    path = "/{organisation_id}/deployments/{deployment_id}/domains/{domain_id}/verify",
    summary = "check a custom domain's DNS records now",
    tag = "domains",
    description = "Reads the TXT record `_autharie-challenge.<name>` and the CNAME of the name in public DNS. The domain is `verified` when both are right, otherwise `pending` with `last_error` saying which is missing or wrong. A resolver that does not answer within 5 seconds leaves the status as it was. At most one check every 10 seconds per domain. Needs the permission to change the deployment's email provider.",
    params(VerifyDomainRoute),
    responses(
        (status = 200, description = "The domain after the check", body = DomainResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not change this deployment", body = ApiError),
        (status = 404, description = "No such deployment or domain", body = ApiError),
        (status = 409, description = "The platform has no DNS zone", body = ApiError),
        (status = 429, description = "The domain was checked less than 10 seconds ago", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn verify_domain_handler(
    VerifyDomainRoute {
        organisation_id,
        deployment_id,
        domain_id,
    }: VerifyDomainRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<DomainResponse>, ApiError> {
    let data = state
        .service
        .verify_domain(
            identity,
            OrganisationId(organisation_id),
            DeploymentId(deployment_id),
            CustomDomainId(domain_id),
        )
        .await?;

    Ok(Response::OK(DomainResponse { data }))
}

#[utoipa::path(
    delete,
    path = "/{organisation_id}/deployments/{deployment_id}/domains/{domain_id}",
    summary = "remove a custom domain",
    tag = "domains",
    description = "Forgets the domain. Its name can be added again. Needs the permission to change the deployment's email provider.",
    params(DomainRoute),
    responses(
        (status = 204, description = "The domain was removed"),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not change this deployment", body = ApiError),
        (status = 404, description = "No such deployment or domain", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn delete_domain_handler(
    DomainRoute {
        organisation_id,
        deployment_id,
        domain_id,
    }: DomainRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<()>, ApiError> {
    state
        .service
        .remove_domain(
            identity,
            OrganisationId(organisation_id),
            DeploymentId(deployment_id),
            CustomDomainId(domain_id),
        )
        .await?;

    Ok(Response::NoContent)
}

#[cfg(test)]
mod tests {
    use autharie_core::{CoreError, custom_domains::CustomDomainError};
    use axum::{http::StatusCode, response::IntoResponse};
    use serde_json::json;

    use super::*;
    use crate::test_helpers::{app_state, user_identity};

    fn status_of(error: CoreError) -> StatusCode {
        ApiError::from(error).into_response().status()
    }

    #[test]
    fn the_name_is_the_only_field_of_the_body() {
        assert!(
            serde_json::from_value::<AddDomainRequest>(json!({ "name": "a.example.com" })).is_ok()
        );
        assert!(serde_json::from_value::<AddDomainRequest>(json!({})).is_err());
        assert!(
            serde_json::from_value::<AddDomainRequest>(json!({ "name": "a.example.com", "x": 1 }))
                .is_err()
        );
    }

    #[test]
    fn an_invalid_name_is_a_400() {
        assert_eq!(
            status_of(CustomDomainError::invalid("bad").into()),
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn a_taken_name_the_limit_and_a_missing_zone_are_a_409() {
        for error in [
            CustomDomainError::NameTaken {
                name: "a.example.com".to_string(),
            },
            CustomDomainError::DomainLimit,
            CustomDomainError::NoZone,
        ] {
            assert_eq!(status_of(error.into()), StatusCode::CONFLICT);
        }
    }

    #[test]
    fn an_unknown_domain_is_a_404_and_a_foreign_deployment_too() {
        assert_eq!(
            status_of(CustomDomainError::NotFound { id: Uuid::nil() }.into()),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            status_of(CoreError::DeploymentNotFound { id: Uuid::nil() }),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn a_second_verify_too_soon_is_a_429() {
        assert_eq!(
            status_of(
                CustomDomainError::TooSoon {
                    retry_after_seconds: 4
                }
                .into()
            ),
            StatusCode::TOO_MANY_REQUESTS
        );
    }

    #[test]
    fn a_missing_permission_is_a_403() {
        assert_eq!(
            status_of(CoreError::PermissionDenied {
                reason: "insufficient permissions".to_string()
            }),
            StatusCode::FORBIDDEN
        );
    }

    #[tokio::test]
    async fn every_handler_maps_a_service_error() {
        let organisation_id = Uuid::nil();
        let deployment_id = Uuid::nil();
        let domain_id = Uuid::nil();

        let listed = list_domains_handler(
            DomainsRoute {
                organisation_id,
                deployment_id,
            },
            State(app_state()),
            Extension(user_identity("user-1")),
        )
        .await;
        let added = add_domain_handler(
            DomainsRoute {
                organisation_id,
                deployment_id,
            },
            State(app_state()),
            Extension(user_identity("user-1")),
            Json(AddDomainRequest {
                name: "a.example.com".to_string(),
            }),
        )
        .await;
        let verified = verify_domain_handler(
            VerifyDomainRoute {
                organisation_id,
                deployment_id,
                domain_id,
            },
            State(app_state()),
            Extension(user_identity("user-1")),
        )
        .await;
        let removed = delete_domain_handler(
            DomainRoute {
                organisation_id,
                deployment_id,
                domain_id,
            },
            State(app_state()),
            Extension(user_identity("user-1")),
        )
        .await;

        assert!(matches!(listed, Err(ApiError::InternalServerError { .. })));
        assert!(matches!(added, Err(ApiError::InternalServerError { .. })));
        assert!(matches!(
            verified,
            Err(ApiError::InternalServerError { .. })
        ));
        assert!(matches!(removed, Err(ApiError::InternalServerError { .. })));
    }
}
