use autharie_core::announcements::ports::AnnouncementService;
use axum::{
    extract::State,
    http::{HeaderValue, header},
    response::IntoResponse,
};
use axum_extra::routing::TypedPath;
use serde::Deserialize;
use utoipa::IntoParams;

use crate::{errors::ApiError, handlers::announcements::AnnouncementImageFile, state::AppState};

const A_YEAR_AND_NEVER_REVALIDATED: &str = "public, max-age=31536000, immutable";

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/announcement-images/{key}")]
pub struct AnnouncementImageRoute {
    pub key: String,
}

#[utoipa::path(
    get,
    path = "/{key}",
    summary = "read the header image of an announcement",
    tag = "announcements",
    description = "Answers without a token, because an `<img>` cannot send one: the key is the \
                   secret. It is 128 random bits and changes on every upload, so the answer \
                   never changes and may be cached for good. The content type is the one read \
                   from the first bytes of the image.",
    params(AnnouncementImageRoute),
    responses(
        (status = 200, description = "The image", content(
            (inline(AnnouncementImageFile) = "image/png"),
            (inline(AnnouncementImageFile) = "image/jpeg"),
            (inline(AnnouncementImageFile) = "image/webp"),
        )),
        (status = 404, description = "No image under this key", body = ApiError),
        (status = 503, description = "This installation stores no announcement images", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    )
)]
pub async fn announcement_image_handler(
    AnnouncementImageRoute { key }: AnnouncementImageRoute,
    State(state): State<AppState>,
) -> Result<axum::response::Response, ApiError> {
    let image = state.service.announcement_image(key).await?;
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
        ],
        image.into_vec(),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use super::*;
    use crate::test_helpers::app_state;

    #[tokio::test]
    async fn a_key_that_is_not_one_is_not_found_before_any_store_is_asked() {
        let result = announcement_image_handler(
            AnnouncementImageRoute {
                key: "nope".to_string(),
            },
            State(app_state()),
        )
        .await;

        let error = result.expect_err("no image");
        assert_eq!(error.into_response().status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn an_installation_without_a_bucket_answers_unavailable() {
        let result = announcement_image_handler(
            AnnouncementImageRoute {
                key: "0123456789abcdef0123456789abcdef".to_string(),
            },
            State(app_state()),
        )
        .await;

        let error = result.expect_err("no store");
        assert_eq!(
            error.into_response().status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
}
