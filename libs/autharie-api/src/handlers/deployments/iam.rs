use autharie_auth::Identity;
use autharie_core::{
    agents::registry::SealingJwk,
    deployments::DeploymentId,
    iam::{
        Envelope, IamOperation,
        entities::{IamFetch, IamInput},
        operation::UserId,
        ports::IamService,
    },
    organisation::OrganisationId,
};
use axum::{
    Extension, Json,
    extract::{State, rejection::JsonRejection},
};
use axum_extra::routing::TypedPath;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/deployments/{deployment_id}/iam/requests")]
pub struct IamRequestsRoute {
    pub organisation_id: Uuid,
    pub deployment_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path(
    "/organisations/{organisation_id}/deployments/{deployment_id}/iam/requests/{request_id}"
)]
pub struct IamRequestRoute {
    pub organisation_id: Uuid,
    pub deployment_id: Uuid,
    pub request_id: Uuid,
}

#[derive(Deserialize, ToSchema)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum IamOperationBody {
    #[serde(rename = "applications.list")]
    ApplicationsList {
        #[schema(minimum = 1, example = 1)]
        page: Option<u32>,
        #[schema(minimum = 1, maximum = 50, example = 25)]
        limit: Option<u32>,
        search: Option<String>,
    },
    #[serde(rename = "applications.get")]
    ApplicationsGet { id: Uuid },
    #[serde(rename = "users.list")]
    UsersList {
        #[schema(minimum = 1, example = 1)]
        page: Option<u32>,
        #[schema(minimum = 1, maximum = 50, example = 25)]
        limit: Option<u32>,
        search: Option<String>,
    },
    #[serde(rename = "users.get")]
    UsersGet { id: Uuid },
    #[serde(rename = "users.create")]
    UsersCreate {
        #[schema(max_length = 254, example = "alice@acme.test")]
        email: String,
        #[schema(max_length = 100)]
        username: Option<String>,
        #[schema(max_length = 100)]
        firstname: Option<String>,
        #[schema(max_length = 100)]
        lastname: Option<String>,
    },
    #[serde(rename = "users.set_enabled")]
    UsersSetEnabled { id: Uuid, enabled: bool },
    #[serde(rename = "users.reset_password")]
    UsersResetPassword { id: Uuid },
    #[serde(rename = "users.unlock")]
    UsersUnlock { id: Uuid },
    #[serde(rename = "users.revoke_sessions")]
    UsersRevokeSessions { id: Uuid },
    #[serde(rename = "users.delete")]
    UsersDelete { id: Uuid },
    #[serde(rename = "admin_access.issue")]
    AdminAccessIssue {},
    #[serde(rename = "admin_user.issue")]
    AdminUserIssue {},
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct IamRequestBody {
    #[schema(example = "master")]
    pub realm: String,
    pub operation: IamOperationBody,
    pub sealing_key: SealingJwk,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct IamRequestAccepted {
    pub data: IamRequestData,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct IamRequestData {
    pub request_id: Uuid,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct IamPending {
    pub status: &'static str,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct IamSealedResult {
    pub envelope: Envelope,
}

#[derive(Serialize, ToSchema, PartialEq)]
#[serde(untagged)]
pub enum IamResultResponse {
    Ready { data: IamSealedResult },
    Pending { data: IamPending },
}

fn refused(rejection: JsonRejection) -> ApiError {
    ApiError::BadRequest {
        reason: rejection.body_text(),
    }
}

fn operation_from(body: IamOperationBody) -> Result<IamOperation, ApiError> {
    match body {
        IamOperationBody::ApplicationsList {
            page,
            limit,
            search,
        } => IamOperation::applications_list(page, limit, search.as_deref()).map_err(|error| {
            ApiError::BadRequest {
                reason: error.to_string(),
            }
        }),
        IamOperationBody::ApplicationsGet { id } => Ok(IamOperation::ApplicationsGet { id }),
        IamOperationBody::UsersList {
            page,
            limit,
            search,
        } => IamOperation::users_list(page, limit, search.as_deref()).map_err(|error| {
            ApiError::BadRequest {
                reason: error.to_string(),
            }
        }),
        IamOperationBody::UsersGet { id } => Ok(IamOperation::UsersGet {
            id: UserId::parse(id),
        }),
        IamOperationBody::UsersCreate {
            email,
            username,
            firstname,
            lastname,
        } => IamOperation::users_create(
            &email,
            username.as_deref(),
            firstname.as_deref(),
            lastname.as_deref(),
        )
        .map_err(|error| ApiError::BadRequest {
            reason: error.to_string(),
        }),
        IamOperationBody::UsersSetEnabled { id, enabled } => Ok(IamOperation::UsersSetEnabled {
            id: UserId::parse(id),
            enabled,
        }),
        IamOperationBody::UsersResetPassword { id } => Ok(IamOperation::UsersResetPassword {
            id: UserId::parse(id),
        }),
        IamOperationBody::UsersUnlock { id } => Ok(IamOperation::UsersUnlock {
            id: UserId::parse(id),
        }),
        IamOperationBody::UsersRevokeSessions { id } => Ok(IamOperation::UsersRevokeSessions {
            id: UserId::parse(id),
        }),
        IamOperationBody::UsersDelete { id } => Ok(IamOperation::UsersDelete {
            id: UserId::parse(id),
        }),
        IamOperationBody::AdminAccessIssue {} => Ok(IamOperation::AdminAccessIssue),
        IamOperationBody::AdminUserIssue {} => Ok(IamOperation::AdminUserIssue),
    }
}

fn input_from(body: IamRequestBody) -> Result<IamInput, ApiError> {
    Ok(IamInput::parse(
        &body.realm,
        operation_from(body.operation)?,
        body.sealing_key,
    )?)
}

#[utoipa::path(
    post,
    path = "/{organisation_id}/deployments/{deployment_id}/iam/requests",
    summary = "ask the data plane for one operation on one realm",
    tag = "iam",
    description = "Records one named operation (`applications.list`, `applications.get`, `users.list`, `users.get`, `users.create`, `users.set_enabled`, `users.reset_password`, `users.unlock`, `users.revoke_sessions`, `users.delete`, `admin_access.issue`, `admin_user.issue`) on one realm of a FerrisKey deployment and hands it to the data plane, which runs it and reports the answer sealed to `sealing_key`, a public RSA JWK (RSA-OAEP-256, at least 2048 bits) the browser generated for this request. Poll `GET /iam/requests/{request_id}` for the answer. The request is audited (who, operation type, realm, request id), never its parameters or its result. A deployment holds at most 10 requests not yet collected or expired. `admin_access.issue` takes no parameters, works in realm `master` only, and answers a new `{ client_id, client_secret }` for the deployment's FerrisKey, replacing the previous one. `admin_user.issue` takes no parameters, works in realm `master` only, refuses API clients, and answers `{ username, password }`: the caller's own email as an administrator of the deployment's FerrisKey, created if missing, with a new temporary password to change at first sign-in. The user operations run in the realm named in the request. `users.get` takes `id` (a UUID) and answers the user with its required actions and sessions. `users.create` takes `email` (required, at most 254 characters, one `@`) and optionally `username` (defaults to the email, at most 100 characters), `firstname` and `lastname` (at most 100 characters), and answers `{ id, username, temporary_password }`. `users.set_enabled` takes `id` and `enabled`. `users.reset_password` takes `id` and answers `{ id, temporary_password }`: a new password to change at first sign-in. `users.unlock`, `users.revoke_sessions` (answers the count revoked) and `users.delete` take `id`. No password is ever sent by the caller, and the parameters of the user operations are neither audited nor kept once the request is handed to the data plane. Reads (`applications.list`, `applications.get`, `users.list`, `users.get`) require VIEW_INSTANCES; every other operation requires MANAGE_INSTANCES.",
    params(IamRequestsRoute),
    request_body = IamRequestBody,
    responses(
        (status = 202, description = "Accepted", body = IamRequestAccepted),
        (status = 400, description = "An unknown operation, a field, the realm or the sealing key is not valid", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not view this deployment", body = ApiError),
        (status = 404, description = "No such deployment", body = ApiError),
        (status = 409, description = "The deployment is not a FerrisKey one", body = ApiError),
        (status = 429, description = "The deployment already holds 10 requests not yet collected or expired", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn create_iam_request_handler(
    IamRequestsRoute {
        organisation_id,
        deployment_id,
    }: IamRequestsRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    body: Result<Json<IamRequestBody>, JsonRejection>,
) -> Result<Response<IamRequestAccepted>, ApiError> {
    let Json(body) = body.map_err(refused)?;
    let input = input_from(body)?;

    let request_id = state
        .service
        .ask_iam(
            identity,
            OrganisationId(organisation_id),
            DeploymentId(deployment_id),
            input,
        )
        .await?;

    Ok(Response::Accepted(IamRequestAccepted {
        data: IamRequestData { request_id },
    }))
}

#[utoipa::path(
    get,
    path = "/{organisation_id}/deployments/{deployment_id}/iam/requests/{request_id}",
    summary = "collect the sealed answer of an IAM request",
    tag = "iam",
    description = "202 while the data plane has not answered; 200 with the envelope the first time it is ready, then 410; 404 when the request is unknown, was asked by somebody else, or expired (5 minutes after it was asked); 422 with the data plane's message when the request failed. The envelope is `{ v, alg, ek, iv, ct }`: an AES-256-GCM ciphertext (AAD = the request id) whose key is sealed with RSA-OAEP-256 to the key sent with the request, base64url without padding. Requires VIEW_INSTANCES.",
    params(IamRequestRoute),
    responses(
        (status = 200, description = "The sealed answer", body = IamResultResponse),
        (status = 202, description = "Not ready yet", body = IamResultResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not view this deployment", body = ApiError),
        (status = 404, description = "Unknown or expired request", body = ApiError),
        (status = 410, description = "Already collected", body = ApiError),
        (status = 422, description = "The request failed; `message` says why", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn get_iam_request_handler(
    IamRequestRoute {
        organisation_id,
        deployment_id,
        request_id,
    }: IamRequestRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<IamResultResponse>, ApiError> {
    let fetched = state
        .service
        .poll_iam(
            identity,
            OrganisationId(organisation_id),
            DeploymentId(deployment_id),
            request_id,
        )
        .await?;

    Ok(match fetched {
        IamFetch::Ready(envelope) => Response::OK(IamResultResponse::Ready {
            data: IamSealedResult { envelope },
        }),
        IamFetch::Pending => Response::Accepted(IamResultResponse::Pending {
            data: IamPending { status: "pending" },
        }),
    })
}

#[cfg(test)]
mod tests {
    use axum::{http::StatusCode, response::IntoResponse};
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use serde_json::{Value, json};

    use super::*;

    fn status_of(error: ApiError) -> StatusCode {
        error.into_response().status()
    }

    fn key() -> Value {
        let mut modulus = vec![0xffu8; 256];
        modulus[255] = 0xfd;
        json!({
            "kty": "RSA",
            "alg": "RSA-OAEP-256",
            "e": "AQAB",
            "n": URL_SAFE_NO_PAD.encode(modulus),
        })
    }

    fn body(operation: Value) -> Value {
        json!({ "realm": "master", "operation": operation, "sealing_key": key() })
    }

    fn read(value: Value) -> Result<IamInput, ApiError> {
        input_from(serde_json::from_value(value).expect("a body"))
    }

    #[test]
    fn a_list_without_parameters_is_read_with_its_defaults() {
        let input = read(body(json!({ "type": "applications.list" }))).expect("accepted");

        assert_eq!(
            input.operation,
            IamOperation::applications_list(None, None, None).unwrap()
        );
        assert_eq!(input.realm.as_str(), "master");
    }

    #[test]
    fn a_list_carries_its_page_limit_and_search() {
        let input = read(body(json!({
            "type": "applications.list", "page": 2, "limit": 50, "search": " web "
        })))
        .expect("accepted");

        assert_eq!(
            input.operation,
            IamOperation::applications_list(Some(2), Some(50), Some("web")).unwrap()
        );
    }

    #[test]
    fn a_get_names_one_application() {
        let id = Uuid::new_v4();
        let input = read(body(json!({ "type": "applications.get", "id": id }))).expect("accepted");

        assert_eq!(input.operation, IamOperation::ApplicationsGet { id });
    }

    #[test]
    fn issuing_admin_access_takes_no_parameters() {
        let input = read(body(json!({ "type": "admin_access.issue" }))).expect("accepted");

        assert_eq!(input.operation, IamOperation::AdminAccessIssue);
        assert_eq!(input.realm.as_str(), "master");
        assert!(
            serde_json::from_value::<IamRequestBody>(body(
                json!({ "type": "admin_access.issue", "client_id": "x" })
            ))
            .is_err()
        );
    }

    #[test]
    fn issuing_an_admin_user_takes_no_parameters() {
        let input = read(body(json!({ "type": "admin_user.issue" }))).expect("accepted");

        assert_eq!(input.operation, IamOperation::AdminUserIssue);
        assert!(
            serde_json::from_value::<IamRequestBody>(body(
                json!({ "type": "admin_user.issue", "email": "someone@else.test" })
            ))
            .is_err()
        );
    }

    #[test]
    fn spec_iam_5_an_operation_that_does_not_exist_is_not_read() {
        for operation in [
            json!({ "type": "applications.delete", "id": Uuid::new_v4() }),
            json!({ "type": "GET /realms/master/clients" }),
            json!({ "type": "applications.get" }),
            json!({ "type": "applications.get", "id": "not-a-uuid" }),
            json!({ "type": "applications.list", "path": "/admin" }),
            json!({ "type": "applications.list", "id": Uuid::new_v4() }),
            json!({}),
        ] {
            assert!(
                serde_json::from_value::<IamRequestBody>(body(operation.clone())).is_err(),
                "{operation}"
            );
        }
    }

    #[test]
    fn spec_iam_5_a_page_or_limit_out_of_range_is_a_400() {
        for operation in [
            json!({ "type": "applications.list", "page": 0 }),
            json!({ "type": "applications.list", "limit": 0 }),
            json!({ "type": "applications.list", "limit": 51 }),
            json!({ "type": "applications.list", "search": "a".repeat(101) }),
        ] {
            assert_eq!(
                status_of(read(body(operation)).expect_err("refused")),
                StatusCode::BAD_REQUEST
            );
        }
    }

    #[test]
    fn spec_iam_6_a_weak_or_wrong_key_is_a_400() {
        let operation = json!({ "type": "applications.list" });
        let mut weak = body(operation.clone());
        weak["sealing_key"]["n"] = json!(URL_SAFE_NO_PAD.encode(vec![0xffu8; 255]));
        let mut ec = body(operation.clone());
        ec["sealing_key"] = json!({ "kty": "EC", "alg": "ES256", "n": "AA", "e": "AQAB" });
        let mut private = body(operation);
        private["sealing_key"]["d"] = json!("AAAA");

        for bad in [weak, ec, private] {
            assert_eq!(
                status_of(read(bad).expect_err("refused")),
                StatusCode::BAD_REQUEST
            );
        }
    }

    #[test]
    fn a_bad_realm_is_a_400() {
        let mut bad = body(json!({ "type": "applications.list" }));
        bad["realm"] = json!("a/b");

        assert_eq!(
            status_of(read(bad).expect_err("refused")),
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn an_unknown_field_is_not_read() {
        let mut extra = body(json!({ "type": "applications.list" }));
        extra["path"] = json!("/admin/realms");

        assert!(serde_json::from_value::<IamRequestBody>(extra).is_err());
    }

    fn user_id() -> Uuid {
        Uuid::from_u128(7)
    }

    #[test]
    fn spec_iam_users_1_every_user_operation_is_read_with_its_parameters() {
        let id = UserId::parse(user_id());
        let cases = [
            (
                json!({ "type": "users.get", "id": user_id() }),
                IamOperation::UsersGet { id },
            ),
            (
                json!({ "type": "users.create", "email": " a@b.test ", "username": "al", "firstname": "Al", "lastname": "Ice" }),
                IamOperation::users_create("a@b.test", Some("al"), Some("Al"), Some("Ice"))
                    .unwrap(),
            ),
            (
                json!({ "type": "users.create", "email": "a@b.test" }),
                IamOperation::users_create("a@b.test", None, None, None).unwrap(),
            ),
            (
                json!({ "type": "users.set_enabled", "id": user_id(), "enabled": false }),
                IamOperation::UsersSetEnabled { id, enabled: false },
            ),
            (
                json!({ "type": "users.reset_password", "id": user_id() }),
                IamOperation::UsersResetPassword { id },
            ),
            (
                json!({ "type": "users.unlock", "id": user_id() }),
                IamOperation::UsersUnlock { id },
            ),
            (
                json!({ "type": "users.revoke_sessions", "id": user_id() }),
                IamOperation::UsersRevokeSessions { id },
            ),
            (
                json!({ "type": "users.delete", "id": user_id() }),
                IamOperation::UsersDelete { id },
            ),
        ];

        for (operation, expected) in cases {
            let input = read(body(operation.clone())).expect("accepted");
            assert_eq!(input.operation, expected, "{operation}");
        }
    }

    #[test]
    fn spec_iam_users_1_a_user_operation_with_an_unknown_field_or_a_bad_shape_is_not_read() {
        for operation in [
            json!({ "type": "users.get", "id": user_id(), "email": "a@b.test" }),
            json!({ "type": "users.get" }),
            json!({ "type": "users.get", "id": "not-a-uuid" }),
            json!({ "type": "users.create", "email": "a@b.test", "password": "x" }),
            json!({ "type": "users.create" }),
            json!({ "type": "users.set_enabled", "id": user_id() }),
            json!({ "type": "users.set_enabled", "id": user_id(), "enabled": "yes" }),
            json!({ "type": "users.reset_password", "id": user_id(), "password": "x" }),
            json!({ "type": "users.unlock", "id": "1" }),
            json!({ "type": "users.revoke_sessions", "id": user_id(), "all": true }),
            json!({ "type": "users.delete", "id": user_id(), "force": true }),
        ] {
            assert!(
                serde_json::from_value::<IamRequestBody>(body(operation.clone())).is_err(),
                "{operation}"
            );
        }
    }

    #[test]
    fn spec_iam_users_1_a_bad_email_or_name_is_a_400() {
        let long_email = format!("{}@b.test", "a".repeat(250));
        for operation in [
            json!({ "type": "users.create", "email": "" }),
            json!({ "type": "users.create", "email": "   " }),
            json!({ "type": "users.create", "email": long_email }),
            json!({ "type": "users.create", "email": "no-at-sign" }),
            json!({ "type": "users.create", "email": "a@b@c" }),
            json!({ "type": "users.create", "email": "a@b.test", "username": "u".repeat(101) }),
            json!({ "type": "users.create", "email": "a@b.test", "firstname": "n".repeat(101) }),
            json!({ "type": "users.create", "email": "a@b.test", "lastname": "n".repeat(101) }),
        ] {
            assert_eq!(
                status_of(read(body(operation)).expect_err("refused")),
                StatusCode::BAD_REQUEST
            );
        }
    }

    #[test]
    fn a_pending_answer_says_so_under_data() {
        let pending = serde_json::to_value(IamResultResponse::Pending {
            data: IamPending { status: "pending" },
        })
        .unwrap();

        assert_eq!(pending, json!({ "data": { "status": "pending" } }));
    }
}
