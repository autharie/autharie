use std::net::{SocketAddr, ToSocketAddrs};

use autharie_auth::{Identity, Token};
use autharie_core::{
    CoreError,
    api_tokens::{ApiTokenId, ports::ApiTokenAuthenticator},
    auth::ports::AuthService,
    oncall::links::ChatActingResolver,
    organisation::{OrganisationId, ports::OrganisationMcpSwitch},
    user::{commands::CreateUserCommand, ports::UserService},
};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderValue, StatusCode, header::AUTHORIZATION},
    middleware::Next,
    response::{IntoResponse, Response},
};
use tracing::{error, info, warn};

use crate::errors::{ApiError, ApiErrorResponse};

pub mod acting;
pub mod action_stuck_signal;
pub mod args;
pub mod auth;
pub mod backup_signal;
pub mod billing;
pub mod billing_periods;
pub mod certificate;
pub mod dataplane_releases;
pub mod delegated;
pub mod deployment_reachability;
pub mod dns;
pub mod drill;
pub mod drill_signal;
pub mod errors;
pub mod handlers;
pub mod heartbeat_signal;
pub mod keys;
pub mod objectstore;
pub mod oncall_bot;
pub mod oncall_paging;
pub mod oncall_purge;
pub mod openapi;
pub mod purge;
pub mod quickwit;
pub mod response;
pub mod retention;
pub mod router;
pub mod signal_notifier;
pub mod signal_notifier_worker;
pub mod state;
pub mod support;
pub mod support_worker;
pub mod telemetry;

pub mod token_scope;
pub mod upgrade_deadline;

#[cfg(test)]
pub(crate) mod test_helpers {
    use std::{sync::Arc, time::Duration};

    use autharie_auth::{Identity, User};
    use autharie_core::AutharieService;
    use sqlx::postgres::PgPoolOptions;

    use crate::{args, state::AppState};

    pub fn app_state() -> AppState {
        let pool = PgPoolOptions::new()
            .acquire_timeout(Duration::from_millis(50))
            .connect_lazy("postgres://user:pass@127.0.0.1:1/db")
            .expect("valid database url");

        AppState {
            args: Arc::new(args::Args::default()),
            service: AutharieService::new(pool),
            certificate_source: None,
            quickwit_search: None,
            quickwit_traces: None,
            billing: None,
            support: None,
            dataplane_releases: None,
            dump_store: None,
        }
    }

    pub fn user_identity(id: &str) -> Identity {
        Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: id.to_string(),
            username: "user".to_string(),
            email: None,
            name: None,
            roles: vec![],
        })
    }
}

pub async fn get_addr(host: &str, port: u16) -> Result<SocketAddr, ApiError> {
    let addrs = format!("{}:{}", host, port)
        .to_socket_addrs()
        .map_err(|e| ApiError::InternalServerError {
            reason: format!("Failed to resolve address: {}", e),
        })?
        .collect::<Vec<SocketAddr>>();

    let socket = match addrs.first() {
        Some(addr) => *addr,
        None => {
            return Err(ApiError::InternalServerError {
                reason: "No socket adresses found".into(),
            });
        }
    };

    Ok(socket)
}

pub async fn run_server(addr: SocketAddr, router: Router) {
    info!("listening on {addr}");

    axum_server::bind(addr)
        .serve(router.into_make_service())
        .await
        .expect("error when start server")
}

const API_TOKEN_PREFIX: &str = autharie_core::api_tokens::TOKEN_PREFIX;

#[derive(Debug)]
pub enum MiddlewareError {
    MissingAuthHeader,
    InvalidAuthHeader,
    AuthenticationFailed(CoreError),
    DelegatedRouteForbidden,
    OncallBotRouteForbidden,
    MalformedActingHeader,
    ActingRefused(CoreError),
    ApiTokenRouteForbidden,
    OrganisationMcpDisabled,
    DelegationCheckFailed(CoreError),
}

impl From<MiddlewareError> for StatusCode {
    fn from(value: MiddlewareError) -> Self {
        match value {
            MiddlewareError::MalformedActingHeader => StatusCode::BAD_REQUEST,
            MiddlewareError::ActingRefused(err) => acting_refusal(&err).0,
            MiddlewareError::MissingAuthHeader => StatusCode::UNAUTHORIZED,
            MiddlewareError::InvalidAuthHeader => StatusCode::UNAUTHORIZED,
            MiddlewareError::AuthenticationFailed(_) => StatusCode::UNAUTHORIZED,
            MiddlewareError::DelegatedRouteForbidden
            | MiddlewareError::OncallBotRouteForbidden
            | MiddlewareError::ApiTokenRouteForbidden
            | MiddlewareError::OrganisationMcpDisabled => StatusCode::FORBIDDEN,
            MiddlewareError::DelegationCheckFailed(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl IntoResponse for MiddlewareError {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            MiddlewareError::MissingAuthHeader => (
                StatusCode::UNAUTHORIZED,
                "E_MISSING_AUTH_HEADER",
                "Authorization header is missing",
            ),
            MiddlewareError::InvalidAuthHeader => (
                StatusCode::UNAUTHORIZED,
                "E_INVALID_AUTH_HEADER",
                "Invalid authorization header",
            ),
            MiddlewareError::AuthenticationFailed(_) => (
                StatusCode::UNAUTHORIZED,
                "E_AUTHENTICATION_FAILED",
                "Authentication failed",
            ),
            MiddlewareError::DelegatedRouteForbidden => (
                StatusCode::FORBIDDEN,
                "E_DELEGATED_ROUTE_FORBIDDEN",
                "This route is not available to AI agents",
            ),
            MiddlewareError::OncallBotRouteForbidden => (
                StatusCode::FORBIDDEN,
                "E_ONCALL_BOT_ROUTE_FORBIDDEN",
                "This route is not available to the on-call bot",
            ),
            MiddlewareError::MalformedActingHeader => (
                StatusCode::BAD_REQUEST,
                "E_MALFORMED_ACTING_HEADER",
                "X-Autharie-Acting-For must read discord:<id>",
            ),
            MiddlewareError::ActingRefused(err) => {
                let (status, code, message) = acting_refusal(&err);
                (status, code, message)
            }
            MiddlewareError::ApiTokenRouteForbidden => (
                StatusCode::FORBIDDEN,
                "E_API_TOKEN_ROUTE_FORBIDDEN",
                "This route is not available to API tokens",
            ),
            MiddlewareError::OrganisationMcpDisabled => (
                StatusCode::FORBIDDEN,
                "E_ORGANISATION_MCP_DISABLED",
                "AI access is turned off for this organisation",
            ),
            MiddlewareError::DelegationCheckFailed(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "E_INTERNAL_SERVER_ERROR",
                "Could not check this organisation's AI access",
            ),
        };

        (status, Json(ApiErrorResponse::new(code, status, message))).into_response()
    }
}

fn acting_refusal(err: &CoreError) -> (StatusCode, &'static str, &'static str) {
    match err {
        CoreError::ChatAccountNotLinked => (
            StatusCode::FORBIDDEN,
            "E_CHAT_ACCOUNT_NOT_LINKED",
            "compte non lié / account not linked",
        ),
        CoreError::IdentityProviderUnavailable { .. } => (
            StatusCode::SERVICE_UNAVAILABLE,
            "E_IDENTITY_PROVIDER_UNAVAILABLE",
            "Could not check that this account is still an operator",
        ),
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "E_INTERNAL_SERVER_ERROR",
            "Could not resolve the account the bot acts for",
        ),
    }
}

pub async fn extract_token_from_bearer(auth_header: &HeaderValue) -> Result<Token, ApiError> {
    let auth_str = auth_header.to_str().map_err(|_| ApiError::TokenNotFound)?;

    if !auth_str.starts_with("Bearer ") {
        return Err(ApiError::TokenNotFound);
    }

    let token = auth_str
        .strip_prefix("Bearer ")
        .ok_or(ApiError::TokenNotFound)?;

    Ok(Token::new(token.to_string()))
}

pub async fn auth_middleware<T>(
    State(state): State<T>,
    req: Request,
    next: Next,
) -> Result<Response, MiddlewareError>
where
    T: AuthService
        + ApiTokenAuthenticator
        + UserService
        + OrganisationMcpSwitch
        + ChatActingResolver
        + Clone
        + Send
        + Sync
        + 'static,
{
    auth_middleware_impl(State(state), req, |req| next.run(req)).await
}

pub(crate) async fn auth_middleware_impl<T, F, Fut>(
    State(state): State<T>,
    mut req: Request,
    next: F,
) -> Result<Response, MiddlewareError>
where
    T: AuthService
        + ApiTokenAuthenticator
        + UserService
        + OrganisationMcpSwitch
        + ChatActingResolver
        + Clone
        + Send
        + Sync
        + 'static,
    F: FnOnce(Request) -> Fut,
    Fut: std::future::Future<Output = Response> + Send,
{
    let auth_header = req
        .headers()
        .get(AUTHORIZATION)
        .ok_or(MiddlewareError::MissingAuthHeader)?;

    let token = extract_token_from_bearer(auth_header)
        .await
        .map_err(|_| MiddlewareError::InvalidAuthHeader)?;

    let identity = if token.as_str().starts_with(API_TOKEN_PREFIX) {
        let identity = state
            .authenticate_api_token(token.as_str())
            .await
            .map_err(|e| {
                if !matches!(e, CoreError::InvalidIdentity) {
                    error!("Auth middleware: failed to check an API token {:?}", e);
                }
                MiddlewareError::AuthenticationFailed(e)
            })?;

        admit_api_token(&identity, req.uri().path())?;
        identity
    } else {
        state.get_identity(token.as_str()).await.map_err(|e| {
            error!("Auth middleware: failed to identify user {:?}", e);
            MiddlewareError::AuthenticationFailed(e)
        })?
    };

    let acting =
        oncall_bot::admit_oncall_bot(&identity, req.headers(), req.method(), req.uri().path())?;

    let acting_for_operator = acting.is_some();
    let identity = match acting {
        Some(actor) => {
            let subject = state
                .resolve_acting(actor.system, &actor.user)
                .await
                .map_err(|e| {
                    warn!("Auth middleware: refused to act for {actor}: {e:?}");
                    MiddlewareError::ActingRefused(e)
                })?;
            oncall_bot::acting_identity(&identity, &actor, &subject)
        }
        None => identity,
    };

    if !acting_for_operator && identity.is_delegated() {
        admit_delegated(&state, &identity, req.method(), req.uri().path()).await?;
    }

    match &identity {
        Identity::User(_) if acting_for_operator => {}
        Identity::User(user) => {
            let name = user.name.clone().unwrap_or_else(|| user.username.clone());
            let email = user
                .email
                .clone()
                .unwrap_or_else(|| format!("{}@local", user.username));

            let command = CreateUserCommand {
                name,
                email,
                sub: user.id.clone(),
            };
            if let Err(err) = state.create_user(command).await {
                error!("Auth middleware: failed to create user {:?}", err);
            }
        }
        Identity::ApiToken(token) => {
            if let Err(err) = state.record_api_token_use(ApiTokenId(token.id)).await {
                warn!(
                    "Auth middleware: failed to record an API token use {:?}",
                    err
                );
            }
        }
        Identity::Client(_) => {}
    }

    req.extensions_mut().insert(identity);

    Ok(next(req).await)
}

fn admit_api_token(identity: &Identity, path: &str) -> Result<(), MiddlewareError> {
    match identity {
        Identity::ApiToken(token) if token_scope::admits(token, path) => Ok(()),
        Identity::ApiToken(_) | Identity::User(_) | Identity::Client(_) => {
            Err(MiddlewareError::ApiTokenRouteForbidden)
        }
    }
}

async fn admit_delegated<T>(
    state: &T,
    identity: &Identity,
    method: &axum::http::Method,
    path: &str,
) -> Result<(), MiddlewareError>
where
    T: OrganisationMcpSwitch,
{
    match delegated::classify(method, path).ok_or(MiddlewareError::DelegatedRouteForbidden)? {
        delegated::Target::UserOrganisations => Ok(()),
        delegated::Target::Platform if identity.is_operator() => Ok(()),
        delegated::Target::Platform => Err(MiddlewareError::DelegatedRouteForbidden),
        delegated::Target::Organisation(id) => {
            let enabled = state
                .mcp_enabled(OrganisationId(id))
                .await
                .map_err(MiddlewareError::DelegationCheckFailed)?;

            if enabled {
                Ok(())
            } else {
                Err(MiddlewareError::OrganisationMcpDisabled)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use autharie_auth::{Identity, User};
    use autharie_core::CoreError;
    use axum::body::Body;
    use axum::http::HeaderValue;
    use axum::response::IntoResponse;
    use std::future::Future;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[tokio::test]
    async fn extract_token_from_bearer_success() {
        let header = HeaderValue::from_str("Bearer token-123").unwrap();
        let token = extract_token_from_bearer(&header).await.unwrap();
        assert_eq!(token.as_str(), "token-123");
    }

    #[tokio::test]
    async fn extract_token_from_bearer_rejects_missing_prefix() {
        let header = HeaderValue::from_str("Token abc").unwrap();
        let result = extract_token_from_bearer(&header).await;
        assert!(matches!(result, Err(ApiError::TokenNotFound)));
    }

    #[tokio::test]
    async fn extract_token_from_bearer_rejects_invalid_header() {
        let header = HeaderValue::from_bytes(b"\xFF").unwrap();
        let result = extract_token_from_bearer(&header).await;
        assert!(matches!(result, Err(ApiError::TokenNotFound)));
    }

    #[tokio::test]
    async fn get_addr_rejects_invalid_host() {
        let result = get_addr("invalid host", 1234).await;
        assert!(matches!(result, Err(ApiError::InternalServerError { .. })));
    }

    #[tokio::test]
    async fn get_addr_accepts_valid_host() {
        let result = get_addr("127.0.0.1", 0).await;
        assert!(result.is_ok());
    }

    #[test]
    fn middleware_error_status_codes() {
        assert_eq!(
            StatusCode::from(MiddlewareError::MissingAuthHeader),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            StatusCode::from(MiddlewareError::InvalidAuthHeader),
            StatusCode::UNAUTHORIZED
        );
    }

    #[test]
    fn middleware_error_into_response_is_unauthorized() {
        let response = MiddlewareError::MissingAuthHeader.into_response();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let response = MiddlewareError::InvalidAuthHeader.into_response();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[derive(Clone)]
    enum TokenAnswer {
        Valid(autharie_auth::ApiToken),
        Unknown,
        Broken,
    }

    #[derive(Clone)]
    struct FakeAuthService {
        fail: bool,
        delegated: bool,
        operator: bool,
        mcp_enabled: bool,
        token: Option<TokenAnswer>,
        touch_fails: bool,
        oidc_calls: Arc<AtomicUsize>,
        token_calls: Arc<AtomicUsize>,
        touches: Arc<AtomicUsize>,
        users_created: Arc<AtomicUsize>,
    }

    impl FakeAuthService {
        fn new(fail: bool) -> Self {
            Self {
                fail,
                delegated: false,
                operator: false,
                mcp_enabled: false,
                token: None,
                touch_fails: false,
                oidc_calls: Arc::default(),
                token_calls: Arc::default(),
                touches: Arc::default(),
                users_created: Arc::default(),
            }
        }

        fn delegated(mcp_enabled: bool) -> Self {
            Self {
                delegated: true,
                mcp_enabled,
                ..Self::new(false)
            }
        }

        fn delegated_operator() -> Self {
            Self {
                operator: true,
                ..Self::delegated(false)
            }
        }

        fn with_token(token: TokenAnswer) -> Self {
            Self {
                token: Some(token),
                ..Self::new(false)
            }
        }
    }

    impl ApiTokenAuthenticator for FakeAuthService {
        fn authenticate_api_token(
            &self,
            _bearer: &str,
        ) -> impl Future<Output = Result<Identity, CoreError>> + Send {
            self.token_calls.fetch_add(1, Ordering::SeqCst);
            let answer = match &self.token {
                Some(TokenAnswer::Valid(token)) => Ok(Identity::ApiToken(token.clone())),
                Some(TokenAnswer::Unknown) | None => Err(CoreError::InvalidIdentity),
                Some(TokenAnswer::Broken) => Err(CoreError::DatabaseError {
                    message: "unreachable".to_string(),
                }),
            };
            Box::pin(async move { answer })
        }

        fn record_api_token_use(
            &self,
            _id: ApiTokenId,
        ) -> impl Future<Output = Result<(), CoreError>> + Send {
            self.touches.fetch_add(1, Ordering::SeqCst);
            let fails = self.touch_fails;
            Box::pin(async move {
                if fails {
                    Err(CoreError::DatabaseError {
                        message: "unreachable".to_string(),
                    })
                } else {
                    Ok(())
                }
            })
        }
    }

    impl OrganisationMcpSwitch for FakeAuthService {
        fn mcp_enabled(
            &self,
            _id: OrganisationId,
        ) -> impl Future<Output = Result<bool, CoreError>> + Send {
            let enabled = self.mcp_enabled;
            Box::pin(async move { Ok(enabled) })
        }
    }

    impl autharie_core::oncall::links::ChatActingResolver for FakeAuthService {}

    impl AuthService for FakeAuthService {
        fn get_identity(
            &self,
            _token: &str,
        ) -> impl Future<Output = Result<Identity, CoreError>> + Send {
            self.oidc_calls.fetch_add(1, Ordering::SeqCst);
            let fail = self.fail;
            let delegated = self.delegated;
            let roles = if self.operator {
                vec![autharie_auth::OPERATOR_ROLE.to_string()]
            } else {
                vec![]
            };
            Box::pin(async move {
                if fail {
                    Err(CoreError::InvalidIdentity)
                } else {
                    Ok(Identity::User(User {
                        scopes: Vec::new(),
                        act: delegated.then(autharie_auth::Actor::default),
                        id: "user-1".to_string(),
                        username: "user".to_string(),
                        email: None,
                        name: None,
                        roles,
                    }))
                }
            })
        }
    }

    impl UserService for FakeAuthService {
        fn create_user(
            &self,
            _command: CreateUserCommand,
        ) -> impl Future<Output = Result<autharie_core::user::User, CoreError>> + Send {
            self.users_created.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                Err(CoreError::DatabaseError {
                    message: "not implemented".to_string(),
                })
            })
        }
    }

    #[tokio::test]
    async fn auth_middleware_impl_rejects_missing_header() {
        let state = FakeAuthService::new(false);
        let req = Request::builder().uri("/").body(Body::empty()).unwrap();

        let result = auth_middleware_impl(State(state), req, |_req| async move {
            StatusCode::OK.into_response()
        })
        .await;

        assert!(matches!(result, Err(MiddlewareError::MissingAuthHeader)));
    }

    #[tokio::test]
    async fn auth_middleware_impl_rejects_invalid_token() {
        let state = FakeAuthService::new(false);
        let req = Request::builder()
            .uri("/")
            .header(AUTHORIZATION, "Token abc")
            .body(Body::empty())
            .unwrap();

        let result = auth_middleware_impl(State(state), req, |_req| async move {
            StatusCode::OK.into_response()
        })
        .await;

        assert!(matches!(result, Err(MiddlewareError::InvalidAuthHeader)));
    }

    #[tokio::test]
    async fn auth_middleware_impl_rejects_failed_identity() {
        let state = FakeAuthService::new(true);
        let req = Request::builder()
            .uri("/")
            .header(AUTHORIZATION, "Bearer token")
            .body(Body::empty())
            .unwrap();

        let result = auth_middleware_impl(State(state), req, |_req| async move {
            StatusCode::OK.into_response()
        })
        .await;

        assert!(matches!(
            result,
            Err(MiddlewareError::AuthenticationFailed(_))
        ));
    }

    #[tokio::test]
    async fn auth_middleware_impl_inserts_identity_on_success() {
        let state = FakeAuthService::new(false);
        let req = Request::builder()
            .uri("/")
            .header(AUTHORIZATION, "Bearer token")
            .body(Body::empty())
            .unwrap();

        let result = auth_middleware_impl(State(state), req, |req| async move {
            let identity = req.extensions().get::<Identity>().cloned();
            let response = if identity.is_some() {
                StatusCode::OK
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            response.into_response()
        })
        .await;

        assert!(matches!(result, Ok(response) if response.status() == StatusCode::OK));
    }

    fn delegated_request(method: &str, path: &str) -> Request {
        Request::builder()
            .method(method)
            .uri(path)
            .header(AUTHORIZATION, "Bearer token")
            .body(Body::empty())
            .unwrap()
    }

    async fn call(state: FakeAuthService, req: Request) -> Result<Response, MiddlewareError> {
        auth_middleware_impl(State(state), req, |_req| async move {
            StatusCode::OK.into_response()
        })
        .await
    }

    const ORG: &str = "6f1c1b0e-5a53-4b9b-8d1e-0a5f3f1f9c11";

    #[tokio::test]
    async fn a_delegated_call_to_an_organisation_with_the_switch_on_passes() {
        let result = call(
            FakeAuthService::delegated(true),
            delegated_request("GET", &format!("/organisations/{ORG}/deployments")),
        )
        .await;

        assert!(matches!(result, Ok(response) if response.status() == StatusCode::OK));
    }

    #[tokio::test]
    async fn a_delegated_call_to_an_organisation_with_the_switch_off_is_refused() {
        let result = call(
            FakeAuthService::delegated(false),
            delegated_request("GET", &format!("/organisations/{ORG}/deployments")),
        )
        .await;

        let Err(error) = result else {
            panic!("the call was let through");
        };
        assert!(matches!(error, MiddlewareError::OrganisationMcpDisabled));
        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["code"], "E_ORGANISATION_MCP_DISABLED");
        assert_eq!(
            body["message"],
            "AI access is turned off for this organisation"
        );
    }

    #[tokio::test]
    async fn a_delegated_call_cannot_patch_the_organisation_even_with_the_switch_on() {
        let result = call(
            FakeAuthService::delegated(true),
            delegated_request("PATCH", &format!("/organisations/{ORG}")),
        )
        .await;

        let Err(error) = result else {
            panic!("the call was let through");
        };
        assert!(matches!(error, MiddlewareError::DelegatedRouteForbidden));
        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["code"], "E_DELEGATED_ROUTE_FORBIDDEN");
    }

    #[tokio::test]
    async fn a_delegated_call_to_a_route_off_the_allowlist_is_refused() {
        let result = call(
            FakeAuthService::delegated(true),
            delegated_request("GET", &format!("/organisations/{ORG}/members")),
        )
        .await;

        assert!(matches!(
            result,
            Err(MiddlewareError::DelegatedRouteForbidden)
        ));
    }

    #[tokio::test]
    async fn an_operator_agent_reaches_the_backoffice() {
        let result = call(
            FakeAuthService::delegated_operator(),
            delegated_request("POST", "/platform/offers"),
        )
        .await;

        assert!(matches!(result, Ok(response) if response.status() == StatusCode::OK));
    }

    #[tokio::test]
    async fn the_agent_of_a_member_who_does_not_operate_cannot_reach_the_backoffice() {
        let result = call(
            FakeAuthService::delegated(true),
            delegated_request("GET", "/platform/offers"),
        )
        .await;

        assert!(matches!(
            result,
            Err(MiddlewareError::DelegatedRouteForbidden)
        ));
    }

    #[tokio::test]
    async fn an_operator_agent_cannot_delete_from_the_backoffice() {
        let result = call(
            FakeAuthService::delegated_operator(),
            delegated_request("DELETE", "/platform/offers/dev"),
        )
        .await;

        assert!(matches!(
            result,
            Err(MiddlewareError::DelegatedRouteForbidden)
        ));
    }

    #[tokio::test]
    async fn the_organisation_list_does_not_need_a_switch() {
        let result = call(
            FakeAuthService::delegated(false),
            delegated_request("GET", "/users/@me/organisations"),
        )
        .await;

        assert!(matches!(result, Ok(response) if response.status() == StatusCode::OK));
    }

    #[tokio::test]
    async fn an_ordinary_call_is_not_subject_to_the_switch_or_the_allowlist() {
        let result = call(
            FakeAuthService::new(false),
            delegated_request("PATCH", &format!("/organisations/{ORG}")),
        )
        .await;

        assert!(matches!(result, Ok(response) if response.status() == StatusCode::OK));
    }

    const TOKEN_ORG: &str = "6f1c1b0e-5a53-4b9b-8d1e-0a5f3f1f9c11";
    const OTHER_ORG: &str = "6f1c1b0e-5a53-4b9b-8d1e-0a5f3f1f9c12";
    const SECRET: &str = "aut_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

    fn api_token() -> autharie_auth::ApiToken {
        autharie_auth::ApiToken::new(
            uuid::Uuid::from_u128(7),
            TOKEN_ORG.parse().unwrap(),
            uuid::Uuid::from_u128(2),
            uuid::Uuid::from_u128(3),
            "ci".to_string(),
        )
    }

    fn token_request(path: &str) -> Request {
        Request::builder()
            .method("GET")
            .uri(path)
            .header(AUTHORIZATION, format!("Bearer {SECRET}"))
            .body(Body::empty())
            .unwrap()
    }

    async fn status_of(result: Result<Response, MiddlewareError>) -> StatusCode {
        match result {
            Ok(response) => response.status(),
            Err(error) => error.into_response().status(),
        }
    }

    #[tokio::test]
    async fn an_aut_bearer_never_reaches_the_identity_provider() {
        for token in [
            TokenAnswer::Valid(api_token()),
            TokenAnswer::Unknown,
            TokenAnswer::Broken,
        ] {
            let state = FakeAuthService::with_token(token);
            let oidc = state.oidc_calls.clone();
            let tokens = state.token_calls.clone();

            let _ = call(
                state,
                token_request(&format!("/organisations/{TOKEN_ORG}/deployments")),
            )
            .await;

            assert_eq!(oidc.load(Ordering::SeqCst), 0);
            assert_eq!(tokens.load(Ordering::SeqCst), 1);
        }
    }

    #[tokio::test]
    async fn any_other_bearer_never_reaches_the_token_authenticator() {
        for bearer in [
            "Bearer token",
            "Bearer AUT_x",
            "Bearer  aut_x",
            "Bearer xaut_x",
        ] {
            let state = FakeAuthService::new(false);
            let oidc = state.oidc_calls.clone();
            let tokens = state.token_calls.clone();
            let request = Request::builder()
                .uri("/")
                .header(AUTHORIZATION, bearer)
                .body(Body::empty())
                .unwrap();

            let _ = call(state, request).await;

            assert_eq!(oidc.load(Ordering::SeqCst), 1, "{bearer}");
            assert_eq!(tokens.load(Ordering::SeqCst), 0, "{bearer}");
        }
    }

    #[tokio::test]
    async fn an_unknown_expired_revoked_or_malformed_token_is_a_401_in_the_usual_shape() {
        let state = FakeAuthService::with_token(TokenAnswer::Unknown);
        let touches = state.touches.clone();

        let Err(error) = call(
            state,
            token_request(&format!("/organisations/{TOKEN_ORG}/deployments")),
        )
        .await
        else {
            panic!("the call was let through");
        };
        let response = error.into_response();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["code"], "E_AUTHENTICATION_FAILED");
        assert_eq!(body["message"], "Authentication failed");
        assert!(!body.to_string().contains(SECRET));
        assert_eq!(touches.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_token_check_that_fails_is_a_401_not_a_pass() {
        let state = FakeAuthService::with_token(TokenAnswer::Broken);

        let result = call(
            state,
            token_request(&format!("/organisations/{TOKEN_ORG}/deployments")),
        )
        .await;

        assert_eq!(status_of(result).await, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn a_token_on_a_route_of_its_own_organisation_is_admitted() {
        let state = FakeAuthService::with_token(TokenAnswer::Valid(api_token()));
        let touches = state.touches.clone();
        let created = state.users_created.clone();
        let req = token_request(&format!("/organisations/{TOKEN_ORG}/deployments"));

        let result = auth_middleware_impl(State(state), req, |req| async move {
            match req.extensions().get::<Identity>() {
                Some(Identity::ApiToken(token)) if token.id == uuid::Uuid::from_u128(7) => {
                    StatusCode::OK.into_response()
                }
                _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            }
        })
        .await;

        assert!(matches!(result, Ok(response) if response.status() == StatusCode::OK));
        assert_eq!(touches.load(Ordering::SeqCst), 1);
        assert_eq!(created.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_failing_last_used_update_does_not_block_the_request() {
        let mut state = FakeAuthService::with_token(TokenAnswer::Valid(api_token()));
        state.touch_fails = true;

        let result = call(
            state,
            token_request(&format!("/organisations/{TOKEN_ORG}/deployments")),
        )
        .await;

        assert!(matches!(result, Ok(response) if response.status() == StatusCode::OK));
    }

    #[tokio::test]
    async fn a_token_is_refused_with_a_403_everywhere_but_its_own_organisation() {
        let refused = [
            format!("/organisations/{OTHER_ORG}/deployments"),
            format!("/organisations/{TOKEN_ORG}"),
            "/users/@me".to_string(),
            "/users/@me/organisations".to_string(),
            "/platform/organisations".to_string(),
            "/platform/estate".to_string(),
            "/dataplanes/heartbeat".to_string(),
            "/actions".to_string(),
            "/organisations".to_string(),
            "/".to_string(),
            format!("/organisations/{TOKEN_ORG}/api-tokens"),
            format!("/organisations/{TOKEN_ORG}/api-tokens/"),
            format!("/organisations/{TOKEN_ORG}/api-tokens/{OTHER_ORG}"),
            format!("/organisations/{TOKEN_ORG}x/deployments"),
            format!("/organisations/{TOKEN_ORG}/../{OTHER_ORG}/deployments"),
            "/organisations/%36f1c1b0e-5a53-4b9b-8d1e-0a5f3f1f9c11/deployments".to_string(),
            format!("/organisations/{TOKEN_ORG}/%61pi-tokens"),
            format!("//organisations/{TOKEN_ORG}/deployments"),
        ];

        for path in refused {
            let state = FakeAuthService::with_token(TokenAnswer::Valid(api_token()));
            let touches = state.touches.clone();
            let created = state.users_created.clone();

            let result = call(state, token_request(&path)).await;

            let Err(error) = result else {
                panic!("{path} was let through");
            };
            assert!(
                matches!(error, MiddlewareError::ApiTokenRouteForbidden),
                "{path}"
            );
            let response = error.into_response();
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{path}");
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["code"], "E_API_TOKEN_ROUTE_FORBIDDEN");
            assert!(!body.to_string().contains(SECRET));
            assert_eq!(touches.load(Ordering::SeqCst), 0, "{path}");
            assert_eq!(created.load(Ordering::SeqCst), 0, "{path}");
        }
    }

    #[tokio::test]
    async fn an_unknown_token_is_a_401_even_on_a_route_it_would_be_refused_on() {
        let state = FakeAuthService::with_token(TokenAnswer::Unknown);

        let result = call(state, token_request("/users/@me")).await;

        assert_eq!(status_of(result).await, StatusCode::UNAUTHORIZED);
    }
}
