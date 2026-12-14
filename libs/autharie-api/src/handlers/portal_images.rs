use autharie_core::portal_images::ports::PortalImageService;
use axum::{
    Router,
    extract::State,
    http::{HeaderValue, header},
    response::IntoResponse,
};
use axum_extra::routing::{RouterExt, TypedPath};
use serde::Deserialize;
use utoipa::{IntoParams, OpenApi};

use crate::{
    errors::ApiError, handlers::deployments::portal_images::PortalImageFile, state::AppState,
};

const NOTHING_RUNS_AND_NOTHING_IS_LOADED: &str =
    "default-src 'none'; style-src 'unsafe-inline'; sandbox";
const A_YEAR_AND_NEVER_REVALIDATED: &str = "public, max-age=31536000, immutable";

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/portal-images/{key}")]
pub struct PortalImageReadRoute {
    pub key: String,
}

#[derive(OpenApi)]
#[openapi(paths(portal_image_handler))]
pub struct PortalImageApiDoc;

pub fn portal_image_routes() -> Router<AppState> {
    Router::new().typed_get(portal_image_handler)
}

#[utoipa::path(
    get,
    path = "/{key}",
    summary = "read an image of a portal page",
    tag = "branding",
    description = "Answers without a token, because an `<img>` on a sign-in page cannot send one: \
                   the key is the secret. It is 128 random bits, never the image's id, and \
                   changes on every upload, so the answer never changes and may be cached for \
                   good. The content type is the one read from the body of the image. Every answer \
                   carries `nosniff` and a Content-Security-Policy that lets nothing run or load, \
                   so an SVG opened directly runs no script. Answers 404 once the image is deleted.",
    params(PortalImageReadRoute),
    responses(
        (status = 200, description = "The image", content(
            (inline(PortalImageFile) = "image/png"),
            (inline(PortalImageFile) = "image/jpeg"),
            (inline(PortalImageFile) = "image/webp"),
            (inline(PortalImageFile) = "image/svg+xml"),
        )),
        (status = 404, description = "No image under this key", body = ApiError),
        (status = 503, description = "This installation stores no portal images", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    )
)]
pub async fn portal_image_handler(
    PortalImageReadRoute { key }: PortalImageReadRoute,
    State(state): State<AppState>,
) -> Result<axum::response::Response, ApiError> {
    let image = state.service.portal_image(key).await?;
    let content_type = HeaderValue::from_static(image.format().content_type());

    Ok((
        [
            (header::CONTENT_TYPE, content_type),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static(A_YEAR_AND_NEVER_REVALIDATED),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
            (
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(NOTHING_RUNS_AND_NOTHING_IS_LOADED),
            ),
        ],
        image.into_vec(),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;

    use super::*;
    use crate::test_helpers::app_state;

    #[tokio::test]
    async fn an_image_is_asked_for_without_a_token() {
        let state = app_state();
        let app = portal_image_routes().with_state(state);
        let status_of = |uri: &'static str| {
            let app = app.clone();
            async move {
                app.oneshot(Request::get(uri).body(Body::empty()).unwrap())
                    .await
                    .unwrap()
                    .status()
            }
        };

        assert_eq!(
            status_of("/portal-images/0123456789abcdef0123456789abcdef").await,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            status_of("/portal-images/nope").await,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn the_router_serves_the_read_outside_the_authenticated_routes() {
        let state = app_state();
        let app = crate::router::router(state).unwrap();

        let unknown = app
            .clone()
            .oneshot(
                Request::get("/portal-images/nope")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let guarded = app
            .oneshot(
                Request::get(
                    "/organisations/00000000-0000-0000-0000-000000000001/deployments/00000000-0000-0000-0000-000000000002/portal-images",
                )
                .body(Body::empty())
                .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
        assert_eq!(guarded.status(), StatusCode::UNAUTHORIZED);
    }
}
