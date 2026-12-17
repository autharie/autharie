use autharie_core::dataplane::cloud_provider::Provider;
use axum_extra::routing::TypedPath;
use serde::Serialize;
use utoipa::ToSchema;

use crate::{errors::ApiError, response::Response};

#[derive(TypedPath)]
#[typed_path("/providers")]
pub struct ProvidersRoute;

#[derive(Serialize, ToSchema, PartialEq)]
pub struct ProviderView {
    pub id: Provider,
    #[schema(example = "Scaleway")]
    pub name: &'static str,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct ProvidersResponse {
    pub data: Vec<ProviderView>,
}

#[utoipa::path(
    get,
    path = "",
    summary = "list the providers this installation serves",
    tag = "billing",
    description = "The cloud providers a deployment can be placed on. Any signed-in member may \
                   read them.",
    responses(
        (status = 200, description = "The providers", body = ProvidersResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn list_providers_handler(
    _: ProvidersRoute,
) -> Result<Response<ProvidersResponse>, ApiError> {
    Ok(Response::OK(ProvidersResponse {
        data: Provider::ALL
            .into_iter()
            .map(|provider| ProviderView {
                id: provider,
                name: provider.display_name(),
            })
            .collect(),
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// @spec-oplace-13
    /// @spec-ovhdev-1
    #[tokio::test]
    async fn the_installation_serves_scaleway_and_ovhcloud() {
        let Response::OK(answer) = list_providers_handler(ProvidersRoute)
            .await
            .expect("an answer")
        else {
            panic!("not a 200");
        };

        assert_eq!(
            serde_json::to_value(&answer).expect("serializable"),
            json!({"data": [
                {"id": "scaleway", "name": "Scaleway"},
                {"id": "ovh", "name": "OVHcloud"},
            ]})
        );
    }
}
