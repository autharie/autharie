use autharie_auth::Identity;
use autharie_core::{
    CoreError,
    billing::TierCode,
    cloud_credentials::{CloudProviderService, ProfileSpec},
    dataplane::{cloud_provider::Provider, credential::CloudCredentialId, value_objects::Region},
    deployments::{
        Deployment, DeploymentKind, DeploymentName,
        commands::CreateDeploymentCommand,
        distribution::{Distribution, DistributionError},
        environment::Environment,
        ports::DeploymentService,
    },
    offers::Offer,
    version::Version,
};
use axum::{Extension, Json, extract::State};
use axum_extra::routing::TypedPath;
use serde::{Deserialize, Serialize};
use std::str::FromStr;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{
    errors::ApiError, handlers::cloud_credentials::profile::ClusterProfileRequest,
    response::Response, state::AppState,
};

#[derive(Deserialize, ToSchema)]
pub struct CreateDeploymentRequest {
    pub name: String,
    pub kind: String,
    pub version: String,

    /// `production`, `staging` or `development`.
    pub environment: String,

    /// Where it runs, with `provider`: both or neither.
    ///
    /// Named, it is the region of that provider the deployment is placed in, and the
    /// answer is `409` when the offer has no room there. Left out, the platform places
    /// it in any region.
    #[serde(default)]
    pub region: Option<String>,

    #[serde(default)]
    #[schema(example = "scaleway")]
    pub provider: Option<String>,

    /// What they are buying: `free`, `sandbox`, `standard`, `scale` or `private`.
    ///
    /// The size and whether the deployment gets a cluster of its own are read
    /// from it. There is no field for either, deliberately: a request that
    /// could send both could contradict the offer it named, and nothing would
    /// be able to say which half was meant.
    pub offer: String,

    #[serde(default)]
    #[schema(example = "standard-2026")]
    pub tier: Option<String>,

    #[serde(default)]
    pub distribution: Option<DistributionRequest>,
}

#[derive(Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DistributionRequest {
    Shared,
    SelfHosted,
    CustomerCloud {
        credential_id: Uuid,
        region: String,
        profile: ClusterProfileRequest,
    },
}

enum RequestedDistribution {
    Shared,
    SelfHosted,
    CustomerCloud {
        credential_id: CloudCredentialId,
        region: Region,
        spec: ProfileSpec,
    },
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct CreateDeploymentResponse {
    #[schema(value_type = Deployment)]
    data: Deployment,
}

struct ParsedCreateDeploymentRequest {
    name: String,
    kind: DeploymentKind,
    version: Version,
    environment: Environment,
    region: Region,
    provider: Option<Provider>,
    offer: Offer,
    tier: Option<TierCode>,
    distribution: RequestedDistribution,
}

impl ParsedCreateDeploymentRequest {
    fn parse(request: CreateDeploymentRequest, default_region: &str) -> Result<Self, ApiError> {
        let refused = |reason: String| ApiError::BadRequest { reason };
        let unprocessable = |reason: String| ApiError::Unprocessable { reason };

        let kind =
            DeploymentKind::from_str(request.kind.as_str()).map_err(|e| refused(e.to_string()))?;

        let version = Version::parse(&request.version).map_err(|e| refused(e.to_string()))?;

        let environment = request
            .environment
            .parse::<Environment>()
            .map_err(|e| refused(e.to_string()))?;

        let offer = request
            .offer
            .parse::<Offer>()
            .map_err(|e| refused(e.to_string()))?;

        let tier = request
            .tier
            .as_deref()
            .map(TierCode::parse)
            .transpose()
            .map_err(|e| ApiError::from(CoreError::from(e)))?;

        let chosen = match (request.region, request.provider) {
            (None, None) => None,
            (Some(region), Some(provider)) => {
                if region.trim().is_empty() {
                    return Err(unprocessable("`region` must not be empty".to_string()));
                }
                let provider = Provider::parse(provider.trim()).ok_or_else(|| {
                    unprocessable(format!("`provider` '{provider}' is not served here"))
                })?;
                Some((Region::new(region.trim().to_string()), provider))
            }
            _ => {
                return Err(unprocessable(
                    "`region` and `provider` go together: name both or neither".to_string(),
                ));
            }
        };

        let platform_region = chosen
            .as_ref()
            .map(|(region, _)| region.clone())
            .unwrap_or_else(|| Region::new(default_region.to_string()));
        let (distribution, region) = match request.distribution {
            None | Some(DistributionRequest::Shared) => {
                (RequestedDistribution::Shared, platform_region)
            }
            Some(DistributionRequest::SelfHosted) => {
                (RequestedDistribution::SelfHosted, platform_region)
            }
            Some(DistributionRequest::CustomerCloud {
                credential_id,
                region,
                profile,
            }) => {
                if kind != DeploymentKind::Ferriskey {
                    return Err(ApiError::from(CoreError::from(
                        DistributionError::NotAllowedForKind { kind },
                    )));
                }

                if chosen.is_some() {
                    return Err(unprocessable(
                        "a customer cloud deployment runs in the region of its cluster: remove `region` and `provider`"
                            .to_string(),
                    ));
                }

                if region.trim().is_empty() {
                    return Err(refused("a customer cloud region is required".to_string()));
                }

                let region = Region::new(region);
                (
                    RequestedDistribution::CustomerCloud {
                        credential_id: CloudCredentialId(credential_id),
                        region: region.clone(),
                        spec: profile.into_spec()?,
                    },
                    region,
                )
            }
        };

        Ok(Self {
            name: request.name,
            kind,
            version,
            environment,
            region,
            provider: chosen.map(|(_, provider)| provider),
            offer,
            tier,
            distribution,
        })
    }
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/deployments")]
pub struct CreateDeploymentRoute {
    pub organisation_id: Uuid,
}

#[utoipa::path(
    post,
    path = "/{organisation_id}/deployments",
    summary = "create deployment",
    tag = "deployments",
    description = "Create a deployment within the specified organisation. `region` and \
                   `provider` go together: named, the deployment is placed there or refused \
                   with `E_OFFER_OUT_OF_STOCK`; left out, the platform chooses.",
    request_body = CreateDeploymentRequest,
    params(CreateDeploymentRoute),
    responses(
        (status = 201, description = "Deployment created successfully", body = CreateDeploymentResponse),
        (status = 400, description = "Invalid request data", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 409, description = "The offer is out of stock where it was asked for", body = ApiError),
        (status = 422, description = "The distribution, the cluster profile, the provider or the region is refused", body = ApiError),
        (status = 502, description = "The provider refused or could not serve the request", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(
        ("bearer_auth" = [])
    )
)]
pub async fn create_deployment_handler(
    CreateDeploymentRoute { organisation_id }: CreateDeploymentRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<CreateDeploymentRequest>,
) -> Result<Response<CreateDeploymentResponse>, ApiError> {
    let organisation_id = organisation_id.into();
    let created_by = crate::acting::acting_user(&identity)?;
    let parsed =
        ParsedCreateDeploymentRequest::parse(request, &state.args.dataplane.default_region)?;

    let distribution = match parsed.distribution {
        RequestedDistribution::Shared => Distribution::Shared,
        RequestedDistribution::SelfHosted => Distribution::SelfHosted,
        RequestedDistribution::CustomerCloud {
            credential_id,
            region,
            spec,
        } => {
            state
                .service
                .resolve_customer_cloud(
                    identity.clone(),
                    organisation_id,
                    credential_id,
                    region,
                    spec,
                )
                .await?
        }
    };

    let command = CreateDeploymentCommand::new(
        organisation_id,
        DeploymentName(parsed.name),
        parsed.kind,
        parsed.version,
        created_by,
        parsed.environment,
        parsed.region,
        parsed.offer,
    )?
    .requesting_tier(parsed.tier)
    .with_distribution(distribution)
    .map_err(CoreError::from)?;
    let command = match parsed.provider {
        Some(provider) => command.pin_region().with_provider(provider),
        None => command,
    };

    let deployment = state.service.create_deployment(identity, command).await?;

    // Best-effort and never awaited: a deployment is created whether or not
    // it can be given a DNS record yet, and a data plane with no address yet
    // is caught up by the reconciliation sweep instead.
    tokio::spawn(crate::dns::reconcile_deployment(
        state.clone(),
        deployment.clone(),
    ));

    Ok(Response::Created(CreateDeploymentResponse {
        data: deployment,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn create_deployment_rejects_invalid_kind() {
        assert!(matches!(
            parse(CreateDeploymentRequest {
                kind: "invalid".to_string(),
                ..a_request()
            }),
            Err(ApiError::BadRequest { .. })
        ));
    }

    #[tokio::test]
    async fn create_deployment_rejects_an_environment_nobody_named() {
        assert!(matches!(
            parse(CreateDeploymentRequest {
                environment: "preprod".to_string(),
                ..a_request()
            }),
            Err(ApiError::BadRequest { .. })
        ));
    }

    #[tokio::test]
    async fn create_deployment_rejects_an_offer_nobody_sells() {
        assert!(matches!(
            parse(CreateDeploymentRequest {
                offer: "enterprise-plus".to_string(),
                ..a_request()
            }),
            Err(ApiError::BadRequest { .. })
        ));
    }

    /// @spec-oplace-13
    #[tokio::test]
    async fn a_request_that_names_a_provider_and_a_region_carries_both() {
        let parsed = parse(CreateDeploymentRequest {
            region: Some("nl-ams".to_string()),
            provider: Some("scaleway".to_string()),
            ..a_request()
        })
        .expect("a valid request");

        assert_eq!(parsed.region.as_str(), "nl-ams");
        assert_eq!(parsed.provider, Some(Provider::Scaleway));
    }

    /// @spec-oplace-15
    #[tokio::test]
    async fn a_region_without_a_provider_and_a_provider_without_a_region_are_unprocessable() {
        for (region, provider) in [(Some("nl-ams"), None), (None, Some("scaleway"))] {
            let refused = parse(CreateDeploymentRequest {
                region: region.map(str::to_string),
                provider: provider.map(str::to_string),
                ..a_request()
            });

            assert!(
                matches!(refused, Err(ApiError::Unprocessable { .. })),
                "{region:?} {provider:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_provider_this_installation_does_not_serve_is_unprocessable() {
        let refused = parse(CreateDeploymentRequest {
            region: Some("eu-west-1".to_string()),
            provider: Some("aws".to_string()),
            ..a_request()
        });

        assert!(matches!(refused, Err(ApiError::Unprocessable { .. })));
    }

    #[tokio::test]
    async fn a_customer_cloud_request_cannot_also_choose_a_platform_region() {
        let refused = parse(CreateDeploymentRequest {
            kind: "ferriskey".to_string(),
            distribution: customer_cloud("fr-par"),
            region: Some("nl-ams".to_string()),
            provider: Some("scaleway".to_string()),
            ..a_request()
        });

        assert!(matches!(refused, Err(ApiError::Unprocessable { .. })));
    }

    /// @spec-oplace-16
    #[tokio::test]
    async fn a_request_that_names_none_runs_where_the_installation_says() {
        assert_eq!(
            parse(a_request()).expect("a valid request").region.as_str(),
            "somewhere-else"
        );
    }

    /// What the offer carries is not something the request can contradict,
    /// because there is nowhere to put a contradiction.
    #[tokio::test]
    async fn the_size_and_the_isolation_are_read_from_the_offer() {
        let parsed = parse(CreateDeploymentRequest {
            offer: "private".to_string(),
            ..a_request()
        })
        .expect("a valid request");

        assert_eq!(parsed.offer, Offer::Private);
        assert_eq!(
            parsed.offer.mode(),
            autharie_core::dataplane::value_objects::DataPlaneMode::Dedicated
        );
    }

    #[tokio::test]
    async fn a_keycloak_deployment_cannot_ask_for_the_customer_cloud_spec_ccp_9() {
        let Err(refused) = parse(CreateDeploymentRequest {
            kind: "keycloak".to_string(),
            distribution: customer_cloud("fr-par"),
            ..a_request()
        }) else {
            panic!("a keycloak deployment was placed in the customer's cloud");
        };

        assert!(
            matches!(refused, ApiError::Unprocessable { .. }),
            "{refused:?}"
        );
    }

    #[tokio::test]
    async fn a_ferriskey_deployment_runs_in_the_region_of_its_cluster() {
        let parsed = parse(CreateDeploymentRequest {
            kind: "ferriskey".to_string(),
            distribution: customer_cloud("fr-par"),
            ..a_request()
        })
        .expect("a valid request");

        assert_eq!(parsed.region.as_str(), "fr-par");
        assert!(matches!(
            parsed.distribution,
            RequestedDistribution::CustomerCloud { .. }
        ));
    }

    #[tokio::test]
    async fn a_request_without_a_distribution_is_shared() {
        let parsed = parse(a_request()).expect("a valid request");

        assert!(matches!(parsed.distribution, RequestedDistribution::Shared));
    }

    #[test]
    fn the_distribution_wire_shape_is_tagged() {
        let shared: DistributionRequest =
            serde_json::from_str(r#"{"type":"shared"}"#).expect("shared");
        let hosted: DistributionRequest =
            serde_json::from_str(r#"{"type":"self_hosted"}"#).expect("self hosted");
        let cloud: DistributionRequest = serde_json::from_str(
            r#"{"type":"customer_cloud","credential_id":"00000000-0000-0000-0000-000000000000","region":"fr-par","profile":{"mode":"dev","control_plane_id":"c","node_type":"n","min_nodes":1,"max_nodes":1,"replication":1}}"#,
        )
        .expect("customer cloud");

        assert!(matches!(shared, DistributionRequest::Shared));
        assert!(matches!(hosted, DistributionRequest::SelfHosted));
        assert!(matches!(cloud, DistributionRequest::CustomerCloud { .. }));
    }

    #[tokio::test]
    async fn a_customer_cloud_without_a_region_is_a_bad_request() {
        let Err(refused) = parse(CreateDeploymentRequest {
            kind: "ferriskey".to_string(),
            distribution: customer_cloud("  "),
            ..a_request()
        }) else {
            panic!("accepted");
        };

        assert!(matches!(refused, ApiError::BadRequest { .. }));
    }

    #[tokio::test]
    async fn a_request_without_a_tier_asks_for_none() {
        assert_eq!(parse(a_request()).expect("a valid request").tier, None);
    }

    #[tokio::test]
    async fn a_request_names_the_tier_it_wants() {
        let parsed = parse(CreateDeploymentRequest {
            tier: Some("standard-2026".to_string()),
            ..a_request()
        })
        .expect("a valid request");

        assert_eq!(
            parsed.tier,
            Some(TierCode::parse("standard-2026").expect("a code"))
        );
    }

    #[tokio::test]
    async fn a_tier_that_is_not_a_tier_code_is_unprocessable() {
        for tier in ["Not Valid", "", "-a", "a_b"] {
            let Err(refused) = parse(CreateDeploymentRequest {
                tier: Some(tier.to_string()),
                ..a_request()
            }) else {
                panic!("{tier:?} was taken for a tier");
            };

            assert!(
                matches!(refused, ApiError::Unprocessable { .. }),
                "{tier:?}: {refused:?}"
            );
        }
    }

    #[test]
    fn the_tier_is_optional_on_the_wire() {
        let request: CreateDeploymentRequest = serde_json::from_str(
            r#"{"name":"d","kind":"ferriskey","version":"1.0.0","environment":"production","offer":"free"}"#,
        )
        .expect("a request without a tier");

        assert_eq!(request.tier, None);
    }

    fn a_request() -> CreateDeploymentRequest {
        CreateDeploymentRequest {
            name: "deployment".to_string(),
            kind: "keycloak".to_string(),
            version: "1.0.0".to_string(),
            environment: "production".to_string(),
            region: None,
            provider: None,
            offer: "standard".to_string(),
            tier: None,
            distribution: None,
        }
    }

    fn customer_cloud(region: &str) -> Option<DistributionRequest> {
        Some(DistributionRequest::CustomerCloud {
            credential_id: Uuid::new_v4(),
            region: region.to_string(),
            profile: ClusterProfileRequest {
                mode: autharie_core::dataplane::cluster_profile::ClusterMode::Dev,
                control_plane_id: "mutualized".to_string(),
                node_type: "small".to_string(),
                min_nodes: 1,
                max_nodes: 1,
                replication: 1,
            },
        })
    }

    fn parse(request: CreateDeploymentRequest) -> Result<ParsedCreateDeploymentRequest, ApiError> {
        ParsedCreateDeploymentRequest::parse(request, "somewhere-else")
    }
}
