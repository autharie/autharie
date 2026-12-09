use std::fmt;

use autharie_auth::Identity;
use autharie_core::{
    api_tokens::{ApiTokenId, ApiTokenView, CreateApiTokenCommand, ports::ApiTokenService},
    organisation::OrganisationId,
    role::RoleId,
};
use axum::{
    body::Bytes,
    extract::{Extension, State},
    http::StatusCode,
};
use axum_extra::routing::TypedPath;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/api-tokens")]
pub struct ApiTokensRoute {
    pub organisation_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/api-tokens/{token_id}")]
pub struct ApiTokenRoute {
    pub organisation_id: Uuid,
    pub token_id: Uuid,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct ListApiTokensResponse {
    pub data: Vec<ApiTokenView>,
}

#[derive(Deserialize, ToSchema)]
pub struct CreateApiTokenRequest {
    /// 1 to 64 characters after trimming, no control character, unique among
    /// the organisation's active tokens.
    pub name: String,

    /// A role of this organisation whose every permission the caller holds.
    pub role_id: Uuid,

    /// 30, 90 or 365, or `null` for a token that never expires. Required: a
    /// request that leaves it out is refused rather than read as "never".
    #[serde(deserialize_with = "Option::deserialize")]
    pub expires_in_days: Option<i64>,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct CreatedApiTokenView {
    #[serde(flatten)]
    pub token: ApiTokenView,

    /// Shown once, here. Only its SHA-256 is kept.
    pub secret: String,
}

impl fmt::Debug for CreatedApiTokenView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreatedApiTokenView")
            .field("token", &self.token)
            .field("secret", &"<redacted>")
            .finish()
    }
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct CreateApiTokenResponse {
    pub data: CreatedApiTokenView,
}

fn request_of(body: &Bytes) -> Result<CreateApiTokenRequest, ApiError> {
    serde_json::from_slice(body).map_err(|_| ApiError::BadRequest {
        reason: "the body must be {\"name\": string, \"role_id\": uuid, \"expires_in_days\": 30 | 90 | 365 | null}".to_string(),
    })
}

#[utoipa::path(
    get,
    path = "/{organisation_id}/api-tokens",
    summary = "list the API tokens of an organisation",
    tag = "api-tokens",
    description = "Active tokens, newest first. A revoked token is not listed, and no secret ever is. Needs the permission to view members. An API token cannot call this.",
    params(ApiTokensRoute),
    responses(
        (status = 200, description = "The active tokens", body = ListApiTokensResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not see the members of this organisation, or is an API token", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn list_api_tokens_handler(
    ApiTokensRoute { organisation_id }: ApiTokensRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<ListApiTokensResponse>, ApiError> {
    let tokens = state
        .service
        .list_api_tokens(identity, OrganisationId(organisation_id))
        .await?;

    Ok(Response::OK(ListApiTokensResponse { data: tokens }))
}

#[utoipa::path(
    post,
    path = "/{organisation_id}/api-tokens",
    summary = "create an API token",
    tag = "api-tokens",
    description = "The token acts in this organisation with the permissions of the role, capped by what its creator holds at the time of each request. The secret is in this answer and nowhere else, ever again. Needs the permission to manage members, and every permission of the role. An API token cannot call this.",
    params(ApiTokensRoute),
    request_body = CreateApiTokenRequest,
    responses(
        (status = 201, description = "The token and its secret", body = CreateApiTokenResponse),
        (status = 400, description = "The request is invalid, or the role is not one of this organisation", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not manage members, does not hold every permission of the role, or is an API token", body = ApiError),
        (status = 409, description = "The name is taken by an active token, or the organisation holds 25 active tokens", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn create_api_token_handler(
    ApiTokensRoute { organisation_id }: ApiTokensRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    body: Bytes,
) -> Result<Response<CreateApiTokenResponse>, ApiError> {
    let request = request_of(&body)?;

    let created = state
        .service
        .create_api_token(
            identity,
            OrganisationId(organisation_id),
            CreateApiTokenCommand {
                name: request.name,
                role_id: RoleId(request.role_id),
                expires_in_days: request.expires_in_days,
            },
        )
        .await?;

    Ok(Response::Created(CreateApiTokenResponse {
        data: CreatedApiTokenView {
            secret: created.secret.expose().to_string(),
            token: created.token,
        },
    }))
}

#[utoipa::path(
    delete,
    path = "/{organisation_id}/api-tokens/{token_id}",
    summary = "revoke an API token",
    tag = "api-tokens",
    description = "The token stops working on its next request. Needs the permission to manage members. An API token cannot call this.",
    params(ApiTokenRoute),
    responses(
        (status = 204, description = "The token is revoked"),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not manage members, or is an API token", body = ApiError),
        (status = 404, description = "No such token in this organisation, or it is already revoked", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn revoke_api_token_handler(
    ApiTokenRoute {
        organisation_id,
        token_id,
    }: ApiTokenRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<StatusCode, ApiError> {
    state
        .service
        .revoke_api_token(
            identity,
            OrganisationId(organisation_id),
            ApiTokenId(token_id),
        )
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(body: &str) -> Result<CreateApiTokenRequest, ApiError> {
        request_of(&Bytes::from(body.to_string()))
    }

    #[test]
    fn expiry_is_required_even_when_it_is_null() {
        let role = Uuid::nil();

        assert!(parsed(&format!(r#"{{"name":"ci","role_id":"{role}"}}"#)).is_err());
        let never = parsed(&format!(
            r#"{{"name":"ci","role_id":"{role}","expires_in_days":null}}"#
        ))
        .expect("null is never");
        assert_eq!(never.expires_in_days, None);
        let days = parsed(&format!(
            r#"{{"name":"ci","role_id":"{role}","expires_in_days":90}}"#
        ))
        .expect("90 days");
        assert_eq!(days.expires_in_days, Some(90));
    }

    #[test]
    fn a_malformed_body_is_a_bad_request() {
        for body in [
            "",
            "{",
            "[]",
            r#"{"name":1,"role_id":"x","expires_in_days":30}"#,
        ] {
            assert!(matches!(parsed(body), Err(ApiError::BadRequest { .. })));
        }
    }

    #[test]
    fn the_created_view_flattens_the_token_beside_its_secret() {
        let view = ApiTokenView {
            id: ApiTokenId(Uuid::nil()),
            name: "ci".to_string(),
            role_id: RoleId(Uuid::nil()),
            role_name: "reader".to_string(),
            created_by: autharie_core::api_tokens::ApiTokenCreator {
                id: Uuid::nil(),
                name: "Creator".to_string(),
            },
            created_at: chrono::Utc::now(),
            expires_at: None,
            last_used_at: None,
        };
        let created = CreatedApiTokenView {
            token: view,
            secret: "aut_x".to_string(),
        };

        let json = serde_json::to_value(&created).expect("serialises");

        assert_eq!(json["secret"], "aut_x");
        assert_eq!(json["name"], "ci");
        assert!(json.get("token").is_none());
        assert!(!format!("{created:?}").contains("aut_x"));
    }
}
