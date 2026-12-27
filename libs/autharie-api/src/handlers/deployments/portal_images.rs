use autharie_auth::Identity;
use autharie_core::{
    deployments::DeploymentId,
    organisation::OrganisationId,
    portal_images::{
        PortalImage as StoredImage, PortalImageFormat, PortalImageId, ports::PortalImageService,
    },
};
use axum::{
    Extension,
    body::Bytes,
    extract::{State, rejection::BytesRejection},
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
};
use axum_extra::routing::TypedPath;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{args::Args, errors::ApiError, response::Response, state::AppState};

pub const PORTAL_IMAGE_BODY_LIMIT: usize = 2 * autharie_core::images::MAX_IMAGE_BYTES;

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/deployments/{deployment_id}/portal-images")]
pub struct PortalImagesRoute {
    pub organisation_id: Uuid,
    pub deployment_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path(
    "/organisations/{organisation_id}/deployments/{deployment_id}/portal-images/{image_id}"
)]
pub struct PortalImageRoute {
    pub organisation_id: Uuid,
    pub deployment_id: Uuid,
    pub image_id: Uuid,
}

#[derive(ToSchema)]
#[schema(value_type = String, format = Binary)]
pub struct PortalImageFile(pub Vec<u8>);

#[derive(Debug, Clone, Copy, Serialize, ToSchema, PartialEq, Eq)]
pub enum PortalImageContentType {
    #[serde(rename = "image/png")]
    #[schema(rename = "image/png")]
    Png,
    #[serde(rename = "image/jpeg")]
    #[schema(rename = "image/jpeg")]
    Jpeg,
    #[serde(rename = "image/webp")]
    #[schema(rename = "image/webp")]
    Webp,
    #[serde(rename = "image/svg+xml")]
    #[schema(rename = "image/svg+xml")]
    Svg,
}

impl From<PortalImageFormat> for PortalImageContentType {
    fn from(format: PortalImageFormat) -> Self {
        use autharie_core::images::ImageFormat;

        match format {
            PortalImageFormat::Raster(ImageFormat::Png) => Self::Png,
            PortalImageFormat::Raster(ImageFormat::Jpeg) => Self::Jpeg,
            PortalImageFormat::Raster(ImageFormat::Webp) => Self::Webp,
            PortalImageFormat::Svg => Self::Svg,
        }
    }
}

#[derive(Debug, Serialize, ToSchema, PartialEq)]
pub struct PortalImage {
    pub id: Uuid,
    #[schema(example = "https://api.autharie.fr/portal-images/0123456789abcdef0123456789abcdef")]
    pub url: String,
    pub content_type: PortalImageContentType,
    pub size_bytes: u64,
    pub created_at: DateTime<Utc>,
}

impl PortalImage {
    fn of(image: StoredImage, base: &str) -> Self {
        Self {
            id: image.id.0,
            url: format!("{base}{}", image.key.path()),
            content_type: image.format.into(),
            size_bytes: image.size_bytes as u64,
            created_at: image.created_at,
        }
    }
}

#[derive(Debug, Serialize, ToSchema, PartialEq)]
pub struct PortalImagesResponse {
    pub data: Vec<PortalImage>,
}

pub fn public_base(args: &Args, headers: &HeaderMap) -> String {
    let configured = args.customer_cloud.control_plane_url.trim();
    if !configured.is_empty() {
        return configured.trim_end_matches('/').to_string();
    }

    let text = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(',').next())
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    let scheme = text("x-forwarded-proto")
        .filter(|scheme| matches!(*scheme, "http" | "https"))
        .unwrap_or("http");
    let host = text("x-forwarded-host")
        .or_else(|| text(header::HOST.as_str()))
        .unwrap_or("localhost");

    format!("{scheme}://{host}")
}

#[utoipa::path(
    post,
    path = "/{organisation_id}/deployments/{deployment_id}/portal-images",
    summary = "upload an image for the portal pages of a deployment",
    tag = "branding",
    description = "The body is the image itself, not a form. PNG, JPEG, WebP or SVG, at most 2 MB; \
                   which one is read from the body and the `Content-Type` header is ignored, so \
                   a text file is refused. An SVG is one whose root element is `svg`; it is \
                   refused when it holds a `script` or `foreignObject` element, an attribute \
                   whose name starts with `on`, or a `javascript:` URL. That check is a second \
                   line of defence, not a sanitiser: the read answer carries a \
                   Content-Security-Policy. A deployment holds at \
                   most 50 images. The answer's `url` is public and needs no token: it is what an \
                   `image` block of a page carries as its `src`. Needs the permission to change \
                   the deployment's email provider.",
    params(PortalImagesRoute),
    request_body(
        content = inline(PortalImageFile),
        content_type = "application/octet-stream",
        description = "The bytes of the image"
    ),
    responses(
        (status = 201, description = "The image was stored", body = PortalImage),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not change this deployment", body = ApiError),
        (status = 404, description = "No such deployment", body = ApiError),
        (status = 409, description = "The deployment already holds 50 images", body = ApiError),
        (status = 413, description = "The image weighs more than 2 MB", body = ApiError),
        (status = 415, description = "The image is not a PNG, a JPEG, a WebP or an SVG, or the SVG holds active content", body = ApiError),
        (status = 503, description = "This installation stores no portal images", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn upload_portal_image_handler(
    PortalImagesRoute {
        organisation_id,
        deployment_id,
    }: PortalImagesRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response<PortalImage>, ApiError> {
    let bytes = body.map_err(|rejection| {
        let reason = rejection.body_text();

        match rejection.into_response().status() {
            StatusCode::PAYLOAD_TOO_LARGE => ApiError::PayloadTooLarge { reason },
            _ => ApiError::BadRequest { reason },
        }
    })?;

    let image = state
        .service
        .upload_portal_image(
            identity,
            OrganisationId(organisation_id),
            DeploymentId(deployment_id),
            bytes.to_vec(),
        )
        .await?;

    Ok(Response::Created(PortalImage::of(
        image,
        &public_base(&state.args, &headers),
    )))
}

#[utoipa::path(
    get,
    path = "/{organisation_id}/deployments/{deployment_id}/portal-images",
    summary = "list the portal images of a deployment",
    tag = "branding",
    description = "Newest first. A deployment holds at most 50. Needs the permission to view the deployment.",
    params(PortalImagesRoute),
    responses(
        (status = 200, description = "The images of the deployment", body = PortalImagesResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not view this deployment", body = ApiError),
        (status = 404, description = "No such deployment", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn list_portal_images_handler(
    PortalImagesRoute {
        organisation_id,
        deployment_id,
    }: PortalImagesRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    headers: HeaderMap,
) -> Result<Response<PortalImagesResponse>, ApiError> {
    let images = state
        .service
        .list_portal_images(
            identity,
            OrganisationId(organisation_id),
            DeploymentId(deployment_id),
        )
        .await?;
    let base = public_base(&state.args, &headers);

    Ok(Response::OK(PortalImagesResponse {
        data: images
            .into_iter()
            .map(|image| PortalImage::of(image, &base))
            .collect(),
    }))
}

#[utoipa::path(
    delete,
    path = "/{organisation_id}/deployments/{deployment_id}/portal-images/{image_id}",
    summary = "delete a portal image",
    tag = "branding",
    description = "Removes the image and its bytes: its url then answers 404, and a page that still shows it shows a broken image. Needs the permission to change the deployment's email provider.",
    params(PortalImageRoute),
    responses(
        (status = 204, description = "The image is gone"),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not change this deployment", body = ApiError),
        (status = 404, description = "No such deployment or image", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn delete_portal_image_handler(
    PortalImageRoute {
        organisation_id,
        deployment_id,
        image_id,
    }: PortalImageRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<()>, ApiError> {
    state
        .service
        .delete_portal_image(
            identity,
            OrganisationId(organisation_id),
            DeploymentId(deployment_id),
            PortalImageId(image_id),
        )
        .await?;

    Ok(Response::NoContent)
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;
    use std::str::FromStr;

    use super::*;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(*name, HeaderValue::from_static(value));
        }
        map
    }

    fn args_with(control_plane_url: &str) -> Args {
        let mut args = Args::default();
        args.customer_cloud.control_plane_url = control_plane_url.to_string();
        args
    }

    #[test]
    fn the_public_base_is_the_configured_control_plane_url_without_a_trailing_slash() {
        assert_eq!(
            public_base(
                &args_with(" https://api.autharie.fr/ "),
                &headers(&[("host", "evil.example")])
            ),
            "https://api.autharie.fr"
        );
    }

    #[test]
    fn without_a_configured_url_the_base_is_what_the_caller_reached() {
        let args = args_with("");

        assert_eq!(
            public_base(&args, &headers(&[("host", "localhost:7777")])),
            "http://localhost:7777"
        );
        assert_eq!(
            public_base(
                &args,
                &headers(&[
                    ("host", "internal:7777"),
                    ("x-forwarded-host", "api.autharie.fr"),
                    ("x-forwarded-proto", "https"),
                ])
            ),
            "https://api.autharie.fr"
        );
        assert_eq!(
            public_base(
                &args,
                &headers(&[("host", "a"), ("x-forwarded-proto", "javascript")])
            ),
            "http://a"
        );
    }

    #[test]
    fn an_image_is_shown_by_its_absolute_url_and_its_type_as_a_media_type() {
        use autharie_core::{
            images::ImageFormat,
            portal_images::{PortalImageId, PortalImageKey},
        };
        let webp = PortalImageFormat::Raster(ImageFormat::Webp);

        let image = StoredImage {
            id: PortalImageId(Uuid::from_u128(1)),
            deployment_id: DeploymentId(Uuid::from_u128(2)),
            key: PortalImageKey::from_str("0123456789abcdef0123456789abcdef").unwrap(),
            format: webp,
            size_bytes: 12,
            created_at: DateTime::parse_from_rfc3339("2026-12-14T10:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
        };

        let written =
            serde_json::to_value(PortalImage::of(image, "https://api.autharie.fr")).unwrap();

        assert_eq!(
            written,
            serde_json::json!({
                "id": "00000000-0000-0000-0000-000000000001",
                "url": "https://api.autharie.fr/portal-images/0123456789abcdef0123456789abcdef",
                "content_type": "image/webp",
                "size_bytes": 12,
                "created_at": "2026-12-14T10:00:00Z",
            })
        );
    }
}
