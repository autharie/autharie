use autharie_auth::Identity;
use axum::{Extension, extract::State};
use axum_extra::routing::TypedPath;

use crate::{
    errors::ApiError,
    handlers::platform::offers_catalogue::{OfferView, OffersResponse},
    response::Response,
    state::AppState,
};

#[derive(TypedPath)]
#[typed_path("/offers")]
pub struct SelectableOffersRoute;

#[utoipa::path(
    get,
    path = "",
    summary = "list the offers a deployment can be created on",
    tag = "billing",
    description = "The selectable offers created in the editor, the legacy ones excluded. Any \
                   signed-in member may read them.",
    responses(
        (status = 200, description = "The selectable offers", body = OffersResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn list_selectable_offers_handler(
    _: SelectableOffersRoute,
    State(state): State<AppState>,
    Extension(_): Extension<Identity>,
) -> Result<Response<OffersResponse>, ApiError> {
    let offers = state.service.list_selectable_offers().await?;

    Ok(Response::OK(OffersResponse {
        data: offers
            .iter()
            .map(|tier| OfferView::of(tier, None))
            .collect(),
    }))
}
