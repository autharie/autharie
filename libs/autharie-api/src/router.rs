use std::time::Duration;

use axum::{
    Router,
    extract::{MatchedPath, Request, State},
    http::{
        HeaderMap, HeaderValue, Method,
        header::{ACCEPT, AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, LOCATION},
    },
    middleware::Next,
    response::{IntoResponse, Response},
    routing::get,
};
use opentelemetry::{global, propagation::Extractor};
use tower_http::{cors::CorsLayer, trace::TraceLayer};
use tracing::{Span, field::Empty, info_span};
use tracing_opentelemetry::OpenTelemetrySpanExt;
use utoipa::OpenApi;
use utoipa_scalar::{Scalar, Servable};
use utoipa_swagger_ui::SwaggerUi;

use crate::{
    errors::ApiError,
    handlers::{
        actions::action_routes, announcements::announcement_routes, audit::audit_routes,
        billing::billing_routes, cloud_credentials::cloud_credential_routes,
        cloud_providers::cloud_providers_routes, dataplanes::dataplanes_routes,
        deployments::deployment_routes, invitations::invitation_routes, logs::logs_routes,
        members::member_routes, metrics::metrics_routes, organisations::organisation_routes,
        permissions::permissions_routes, platform::platform_routes,
        portal_images::portal_image_routes, regions::regions_routes, releases::releases_routes,
        roles::role_routes, support::support_routes, traces::traces_routes, users::user_routes,
    },
    openapi::ApiDoc,
    state::AppState,
};

pub async fn service_auth_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    service_auth(State(state.service), req, |req| next.run(req)).await
}

async fn service_auth<T, F, Fut>(State(state): State<T>, req: Request, next: F) -> Response
where
    T: autharie_core::auth::ports::AuthService
        + autharie_core::api_tokens::ports::ApiTokenAuthenticator
        + autharie_core::user::ports::UserService
        + autharie_core::organisation::ports::OrganisationMcpSwitch
        + autharie_core::oncall::links::ChatActingResolver
        + Clone
        + Send
        + Sync
        + 'static,
    F: FnOnce(Request) -> Fut,
    Fut: std::future::Future<Output = Response> + Send,
{
    match crate::auth_middleware_impl(State(state), req, next).await {
        Ok(response) => response,
        Err(err) => err.into_response(),
    }
}

async fn handler() -> &'static str {
    "Autharie API is running"
}

struct HeaderExtractor<'a>(&'a HeaderMap);

impl Extractor for HeaderExtractor<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).and_then(|value| value.to_str().ok())
    }

    fn keys(&self) -> Vec<&str> {
        self.0.keys().map(|key| key.as_str()).collect()
    }
}

fn request_span(request: &Request) -> Span {
    let method = request.method().as_str();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or("unmatched", MatchedPath::as_str);

    let span = info_span!(
        "http_request",
        otel.name = format!("{method} {route}"),
        otel.kind = "server",
        otel.status_code = Empty,
        http.request.method = method,
        http.route = route,
        url.path = request.uri().path(),
        http.response.status_code = Empty,
    );

    let parent = global::get_text_map_propagator(|propagator| {
        propagator.extract(&HeaderExtractor(request.headers()))
    });
    let _ = span.set_parent(parent);

    span
}

fn record_response<B>(response: &axum::http::Response<B>, _latency: Duration, span: &Span) {
    let status = response.status();
    span.record("http.response.status_code", status.as_u16());
    if status.is_server_error() {
        span.record("otel.status_code", "ERROR");
    }
}

pub fn router(state: AppState) -> Result<Router, ApiError> {
    let trace_layer = TraceLayer::new_for_http()
        .make_span_with(request_span)
        .on_response(record_response);

    let openapi = ApiDoc::openapi();

    let allowed_origins = state
        .args
        .server
        .allowed_origins
        .iter()
        .map(|origin| {
            HeaderValue::from_str(origin).map_err(|e| ApiError::InternalServerError {
                reason: format!("invalid allowed origin '{}': {e}", origin),
            })
        })
        .collect::<Result<Vec<HeaderValue>, ApiError>>()?;

    let cors = CorsLayer::new()
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::DELETE,
            Method::PUT,
            Method::PATCH,
            Method::OPTIONS,
        ])
        .allow_origin(allowed_origins)
        .allow_headers([
            AUTHORIZATION,
            CONTENT_TYPE,
            CONTENT_LENGTH,
            ACCEPT,
            LOCATION,
        ])
        .allow_credentials(true);

    let router = Router::new()
        .merge(Scalar::with_url("/scalar", openapi.clone()))
        .merge(SwaggerUi::new("/swagger").url("/api-docs/openapi.json", openapi.clone()))
        .merge(organisation_routes(state.clone()))
        .merge(role_routes(state.clone()))
        .merge(member_routes(state.clone()))
        .merge(permissions_routes(state.clone()))
        .merge(invitation_routes(state.clone()))
        .merge(support_routes(state.clone()))
        .merge(deployment_routes(state.clone()))
        .merge(cloud_credential_routes(state.clone()))
        .merge(cloud_providers_routes(state.clone()))
        .merge(action_routes(state.clone()))
        .merge(audit_routes(state.clone()))
        .merge(logs_routes(state.clone()))
        .merge(traces_routes(state.clone()))
        .merge(user_routes(state.clone()))
        .merge(announcement_routes(state.clone()))
        .merge(portal_image_routes())
        .merge(dataplanes_routes(state.clone()))
        .merge(regions_routes(state.clone()))
        .merge(releases_routes(state.clone()))
        .merge(metrics_routes(state.clone()))
        .merge(platform_routes(state.clone()))
        .merge(billing_routes(state.clone()))
        .layer(trace_layer)
        .route("/", get(handler))
        .layer(cors)
        .with_state(state);

    Ok(router)
}

#[cfg(test)]
mod tests {
    use super::handler;
    use super::router;
    use super::service_auth;
    use crate::test_helpers::app_state;
    use autharie_auth::{Identity, User};
    use autharie_core::CoreError;
    use autharie_core::auth::ports::AuthService;
    use autharie_core::user::{commands::CreateUserCommand, ports::UserService};
    use axum::body::Body;
    use axum::extract::{Request, State};
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use std::future::Future;

    #[tokio::test]
    async fn router_builds() {
        let state = app_state();
        let result = router(state);
        assert!(result.is_ok());
    }

    fn app_state_with_origins(origins: &[&str]) -> crate::state::AppState {
        let mut state = app_state();
        let mut args = (*state.args).clone();
        args.server.allowed_origins = origins.iter().map(|o| o.to_string()).collect();
        state.args = std::sync::Arc::new(args);
        state
    }

    #[tokio::test]
    async fn router_builds_with_configured_origins() {
        let state =
            app_state_with_origins(&["http://localhost:5173", "https://console.autharie.fr"]);
        assert!(router(state).is_ok());
    }

    #[tokio::test]
    async fn router_rejects_invalid_allowed_origin() {
        let state = app_state_with_origins(&["http://exa\nmple.com"]);

        let err = router(state).expect_err("invalid origin must not build a router");

        assert!(
            matches!(err, crate::errors::ApiError::InternalServerError { ref reason } if reason.contains("http://exa\nmple.com")),
            "unexpected error: {err:?}"
        );
    }

    #[derive(Clone, Default)]
    struct SpanRecorder(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

    struct RouteVisitor<'a>(&'a mut Option<String>);

    impl tracing::field::Visit for RouteVisitor<'_> {
        fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
            if field.name() == "http.route" {
                *self.0 = Some(value.to_string());
            }
        }

        fn record_debug(&mut self, _: &tracing::field::Field, _: &dyn std::fmt::Debug) {}
    }

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for SpanRecorder {
        fn on_new_span(
            &self,
            attrs: &tracing::span::Attributes<'_>,
            _: &tracing::span::Id,
            _: tracing_subscriber::layer::Context<'_, S>,
        ) {
            if attrs.metadata().name() == "http_request" {
                let mut route = None;
                attrs.record(&mut RouteVisitor(&mut route));
                self.0.lock().unwrap().push(route.unwrap_or_default());
            }
        }
    }

    async fn traced_routes(path: &str) -> Vec<String> {
        use tower::ServiceExt;
        use tracing::instrument::WithSubscriber;
        use tracing_subscriber::layer::SubscriberExt;

        let recorder = SpanRecorder::default();
        let subscriber = tracing_subscriber::registry().with(recorder.clone());
        let app = router(app_state()).unwrap();

        app.oneshot(Request::get(path).body(Body::empty()).unwrap())
            .with_subscriber(subscriber)
            .await
            .unwrap();

        recorder.0.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn health_check_is_not_traced() {
        assert!(traced_routes("/").await.is_empty());
    }

    #[tokio::test]
    async fn api_requests_are_traced_by_route() {
        assert_eq!(
            traced_routes("/api-docs/openapi.json").await,
            vec!["/api-docs/openapi.json".to_string()]
        );
    }

    #[tokio::test]
    async fn handler_returns_ok_message() {
        let message = handler().await;
        assert_eq!(message, "Autharie API is running");
    }

    #[derive(Clone)]
    struct FakeAuthService {
        fail: bool,
    }

    impl autharie_core::organisation::ports::OrganisationMcpSwitch for FakeAuthService {
        fn mcp_enabled(
            &self,
            _id: autharie_core::organisation::OrganisationId,
        ) -> impl Future<Output = Result<bool, CoreError>> + Send {
            Box::pin(async move { Ok(true) })
        }
    }

    impl autharie_core::oncall::links::ChatActingResolver for FakeAuthService {}

    impl AuthService for FakeAuthService {
        fn get_identity(
            &self,
            _token: &str,
        ) -> impl Future<Output = Result<Identity, CoreError>> + Send {
            let fail = self.fail;
            Box::pin(async move {
                if fail {
                    Err(CoreError::InvalidIdentity)
                } else {
                    Ok(Identity::User(User {
                        scopes: Vec::new(),
                        act: None,
                        id: "user-1".to_string(),
                        username: "user".to_string(),
                        email: None,
                        name: None,
                        roles: vec![],
                    }))
                }
            })
        }
    }

    impl autharie_core::api_tokens::ports::ApiTokenAuthenticator for FakeAuthService {
        fn authenticate_api_token(
            &self,
            _bearer: &str,
        ) -> impl Future<Output = Result<Identity, CoreError>> + Send {
            Box::pin(async move { Err(CoreError::InvalidIdentity) })
        }

        fn record_api_token_use(
            &self,
            _id: autharie_core::api_tokens::ApiTokenId,
        ) -> impl Future<Output = Result<(), CoreError>> + Send {
            Box::pin(async move { Ok(()) })
        }
    }

    impl UserService for FakeAuthService {
        fn create_user(
            &self,
            _command: CreateUserCommand,
        ) -> impl Future<Output = Result<autharie_core::user::User, CoreError>> + Send {
            Box::pin(async move {
                Err(CoreError::DatabaseError {
                    message: "not implemented".to_string(),
                })
            })
        }
    }

    #[tokio::test]
    async fn service_auth_returns_unauthorized_on_missing_header() {
        let state = FakeAuthService { fail: false };
        let req = Request::builder().uri("/").body(Body::empty()).unwrap();

        let response = service_auth(State(state), req, |_req| async move {
            StatusCode::OK.into_response()
        })
        .await;

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn service_auth_passes_through_on_success() {
        let state = FakeAuthService { fail: false };
        let req = Request::builder()
            .uri("/")
            .header(axum::http::header::AUTHORIZATION, "Bearer token")
            .body(Body::empty())
            .unwrap();

        let response = service_auth(State(state), req, |_req| async move {
            StatusCode::OK.into_response()
        })
        .await;

        assert_eq!(response.status(), StatusCode::OK);
    }
}
