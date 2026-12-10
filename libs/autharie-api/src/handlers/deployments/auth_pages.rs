use autharie_auth::Identity;
use autharie_core::{
    auth_pages::{AuthPage, AuthPageError, PageSave, PageType, ports::AuthPageService},
    deployments::DeploymentId,
    organisation::OrganisationId,
    themes::{parse_realm, value_objects::ThemeRealm},
};
use axum::{Extension, body::Bytes, extract::State};
use axum_extra::routing::TypedPath;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/deployments/{deployment_id}/branding/{realm}/pages")]
pub struct AuthPagesRoute {
    pub organisation_id: Uuid,
    pub deployment_id: Uuid,
    pub realm: String,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path(
    "/organisations/{organisation_id}/deployments/{deployment_id}/branding/{realm}/pages/{page_type}"
)]
pub struct AuthPageRoute {
    pub organisation_id: Uuid,
    pub deployment_id: Uuid,
    pub realm: String,
    pub page_type: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PutAuthPageBody {
    #[schema(value_type = Object, example = json!({ "va": "center", "tree": [] }))]
    pub document: serde_json::Value,
    #[serde(default)]
    #[schema(value_type = Option<i64>, minimum = 1)]
    pub version: Option<i64>,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct AuthPagesResponse {
    pub data: Vec<AuthPage>,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct AuthPageResponse {
    pub data: AuthPage,
}

fn realm_of(realm: &str) -> Result<ThemeRealm, ApiError> {
    parse_realm(realm).map_err(|error| ApiError::BadRequest {
        reason: error.to_string(),
    })
}

fn page_type_of(page_type: &str) -> Result<PageType, ApiError> {
    PageType::parse(page_type).map_err(|error| ApiError::BadRequest {
        reason: error.to_string(),
    })
}

fn save_of(body: &Bytes) -> Result<PageSave, ApiError> {
    PageSave::from_body(body).map_err(|error| match error {
        AuthPageError::Invalid { .. } | AuthPageError::VersionConflict => ApiError::BadRequest {
            reason: error.to_string(),
        },
    })
}

#[utoipa::path(
    get,
    path = "/{organisation_id}/deployments/{deployment_id}/branding/{realm}/pages",
    summary = "list the authentication pages of a realm",
    tag = "branding",
    description = "The page types of the realm that have a stored document, sorted by `page_type`. Needs the permission that reads the realm's themes.",
    params(AuthPagesRoute),
    responses(
        (status = 200, description = "The stored pages", body = AuthPagesResponse),
        (status = 400, description = "The realm is not valid", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not view this deployment", body = ApiError),
        (status = 404, description = "No such deployment", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn list_auth_pages_handler(
    AuthPagesRoute {
        organisation_id,
        deployment_id,
        realm,
    }: AuthPagesRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<AuthPagesResponse>, ApiError> {
    let data = state
        .service
        .list_pages(
            identity,
            OrganisationId(organisation_id),
            DeploymentId(deployment_id),
            realm_of(&realm)?,
        )
        .await?;

    Ok(Response::OK(AuthPagesResponse { data }))
}

#[utoipa::path(
    put,
    path = "/{organisation_id}/deployments/{deployment_id}/branding/{realm}/pages/{page_type}",
    summary = "save an authentication page",
    tag = "branding",
    description = "Stores the document of a page type. The first save is version 1 and each save adds one. Without `version` the page is created, and it is a 409 when it already exists. With `version` it must match the stored one, or it is a 409. The body is at most 128 KiB. Needs the permission that changes the realm's themes.",
    params(AuthPageRoute),
    request_body = PutAuthPageBody,
    responses(
        (status = 200, description = "The page as saved", body = AuthPageResponse),
        (status = 400, description = "The page type, the realm or the document (field named in the message) is not valid, or the body is over 128 KiB", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not change this deployment", body = ApiError),
        (status = 404, description = "No such deployment", body = ApiError),
        (status = 409, description = "The version is stale or missing, or none exists for a page that is not stored", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn put_auth_page_handler(
    AuthPageRoute {
        organisation_id,
        deployment_id,
        realm,
        page_type,
    }: AuthPageRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    body: Bytes,
) -> Result<Response<AuthPageResponse>, ApiError> {
    let realm = realm_of(&realm)?;
    let page_type = page_type_of(&page_type)?;
    let save = save_of(&body)?;

    let data = state
        .service
        .put_page(
            identity,
            OrganisationId(organisation_id),
            DeploymentId(deployment_id),
            realm,
            page_type,
            save,
        )
        .await?;

    Ok(Response::OK(AuthPageResponse { data }))
}

#[utoipa::path(
    delete,
    path = "/{organisation_id}/deployments/{deployment_id}/branding/{realm}/pages/{page_type}",
    summary = "reset an authentication page",
    tag = "branding",
    description = "Removes the stored document of a page type. Answers 204 when nothing was stored. Needs the permission that changes the realm's themes.",
    params(AuthPageRoute),
    responses(
        (status = 204, description = "The page is not stored any more"),
        (status = 400, description = "The page type or the realm is not valid", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not change this deployment", body = ApiError),
        (status = 404, description = "No such deployment", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn delete_auth_page_handler(
    AuthPageRoute {
        organisation_id,
        deployment_id,
        realm,
        page_type,
    }: AuthPageRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<()>, ApiError> {
    state
        .service
        .delete_page(
            identity,
            OrganisationId(organisation_id),
            DeploymentId(deployment_id),
            realm_of(&realm)?,
            page_type_of(&page_type)?,
        )
        .await?;

    Ok(Response::NoContent)
}

#[cfg(test)]
mod tests {
    use autharie_core::CoreError;
    use axum::{http::StatusCode, response::IntoResponse};
    use serde_json::json;

    use super::*;
    use crate::test_helpers::{app_state, user_identity};

    fn status_of(error: CoreError) -> StatusCode {
        ApiError::from(error).into_response().status()
    }

    #[test]
    fn a_bad_document_is_a_400_a_stale_version_a_409() {
        assert_eq!(
            status_of(AuthPageError::invalid("tree[0].id is required").into()),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            status_of(AuthPageError::VersionConflict.into()),
            StatusCode::CONFLICT
        );
    }

    #[test]
    fn an_unknown_page_type_or_realm_is_a_400() {
        assert!(matches!(
            page_type_of("nope"),
            Err(ApiError::BadRequest { .. })
        ));
        assert!(page_type_of("login").is_ok());
        assert!(matches!(
            realm_of("bad realm"),
            Err(ApiError::BadRequest { .. })
        ));
    }

    #[test]
    fn a_body_over_128_kib_is_a_400() {
        let body = Bytes::from(vec![b' '; 128 * 1024 + 1]);

        assert!(matches!(save_of(&body), Err(ApiError::BadRequest { .. })));
    }

    #[test]
    fn the_body_has_two_fields() {
        let body = json!({ "document": { "va": "top", "tree": [] }, "version": 2 });
        assert!(serde_json::from_value::<PutAuthPageBody>(body).is_ok());
        assert!(serde_json::from_value::<PutAuthPageBody>(json!({ "x": 1 })).is_err());
    }

    #[test]
    fn a_missing_permission_and_a_foreign_deployment_are_403_and_404() {
        assert_eq!(
            status_of(CoreError::PermissionDenied {
                reason: "insufficient permissions".to_string()
            }),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            status_of(CoreError::DeploymentNotFound { id: Uuid::nil() }),
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn every_handler_maps_a_service_error() {
        let route = || AuthPageRoute {
            organisation_id: Uuid::nil(),
            deployment_id: Uuid::nil(),
            realm: "master".to_string(),
            page_type: "login".to_string(),
        };

        let listed = list_auth_pages_handler(
            AuthPagesRoute {
                organisation_id: Uuid::nil(),
                deployment_id: Uuid::nil(),
                realm: "master".to_string(),
            },
            State(app_state()),
            Extension(user_identity("user-1")),
        )
        .await;
        let saved = put_auth_page_handler(
            route(),
            State(app_state()),
            Extension(user_identity("user-1")),
            Bytes::from_static(br#"{"document":{"va":"top","tree":[]}}"#),
        )
        .await;
        let removed = delete_auth_page_handler(
            route(),
            State(app_state()),
            Extension(user_identity("user-1")),
        )
        .await;

        assert!(matches!(listed, Err(ApiError::InternalServerError { .. })));
        assert!(matches!(saved, Err(ApiError::InternalServerError { .. })));
        assert!(matches!(removed, Err(ApiError::InternalServerError { .. })));
    }
}
