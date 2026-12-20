use autharie_auth::Identity;
use autharie_core::oncall::paging::{PageId, PageView};
use axum::{Extension, extract::State};
use axum_extra::routing::TypedPath;
use chrono::Utc;
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/platform/oncall/pages/{page_id}/ack")]
pub struct OncallPageAckRoute {
    pub page_id: Uuid,
}

#[utoipa::path(
    post,
    path = "/oncall/pages/{page_id}/ack",
    summary = "acknowledge a page",
    tag = "platform",
    description = "The acting operator has seen the page: it stops escalating. Acknowledging \
                   a page twice changes nothing. Requires operate_fleet.",
    params(OncallPageAckRoute),
    responses(
        (status = 200, description = "The page, acknowledged", body = PageView),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller is not an operator", body = ApiError),
        (status = 404, description = "No such page", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn ack_oncall_page_handler(
    OncallPageAckRoute { page_id }: OncallPageAckRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<PageView>, ApiError> {
    let view = state
        .service
        .acknowledge_oncall_page(identity, PageId(page_id), Utc::now())
        .await?;

    Ok(Response::OK(view))
}
