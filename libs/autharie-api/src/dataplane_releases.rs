//! The data plane versions that exist, read from the registry the images are
//! published to.
//!
//! An upgrade sets the tag of the operator, Herald and Genesis images to the
//! version asked for, so a version is only one a data plane can run when all
//! three images carry it. Asking the registry rather than keeping a list means
//! a release is offered the moment its images are pushed, and a version that
//! was never pushed is never offered.

use autharie_telemetry::{Peer, TracedSend};
use std::{
    collections::BTreeSet,
    sync::Mutex,
    time::{Duration, Instant},
};

use autharie_core::version::Version;
use reqwest::{StatusCode, header};
use serde::Deserialize;
use url::Url;

use crate::args::DataPlaneArgs;

const COMPONENTS: [&str; 3] = ["operator", "herald", "genesis"];
const FRESH_FOR: Duration = Duration::from_secs(300);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const PAGE_SIZE: &str = "1000";

#[derive(Debug, thiserror::Error)]
#[error("the image registry could not list the data plane versions: {0}")]
pub struct RegistryUnavailable(String);

pub struct DataplaneReleases {
    client: reqwest::Client,
    registry: Url,
    repository: String,
    cached: Mutex<Option<(Instant, Vec<Version>)>>,
}

#[derive(Deserialize)]
struct TagList {
    #[serde(default)]
    tags: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Token {
    #[serde(alias = "access_token")]
    token: String,
}

impl DataplaneReleases {
    pub fn new(registry: Url, repository: impl Into<String>) -> Self {
        Self {
            client: reqwest::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .build()
                .unwrap_or_default(),
            registry,
            repository: repository.into(),
            cached: Mutex::new(None),
        }
    }

    /// `None` when no registry is configured, or when the one configured is
    /// not a URL: the version list then answers that it cannot list, rather
    /// than the control plane failing to start over it.
    pub fn from_args(args: &DataPlaneArgs) -> Option<Self> {
        let registry = args.release_registry.trim();
        if registry.is_empty() {
            return None;
        }
        match Url::parse(registry) {
            Ok(url) => Some(Self::new(url, args.release_repository.trim())),
            Err(error) => {
                tracing::warn!(%error, registry, "DATAPLANE_RELEASE_REGISTRY is not a URL: no data plane version will be offered");
                None
            }
        }
    }

    /// Every version all three images carry, newest first.
    pub async fn published(&self) -> Result<Vec<Version>, RegistryUnavailable> {
        if let Some((at, versions)) = self.cached.lock().expect("not poisoned").as_ref()
            && at.elapsed() < FRESH_FOR
        {
            return Ok(versions.clone());
        }

        let mut tag_sets = Vec::with_capacity(COMPONENTS.len());
        for component in COMPONENTS {
            tag_sets.push(
                self.tags(&format!("{}-{component}", self.repository))
                    .await?,
            );
        }
        let versions = common_versions(&tag_sets);

        *self.cached.lock().expect("not poisoned") = Some((Instant::now(), versions.clone()));
        Ok(versions)
    }

    async fn tags(&self, repository: &str) -> Result<Vec<String>, RegistryUnavailable> {
        let url = self
            .registry
            .join(&format!("v2/{repository}/tags/list"))
            .map_err(|error| RegistryUnavailable(error.to_string()))?;

        let first = self.list(url.clone(), None).await?;
        let response = if first.status() == StatusCode::UNAUTHORIZED {
            let token = self.token(&first).await?;
            self.list(url, Some(&token)).await?
        } else {
            first
        };

        if !response.status().is_success() {
            return Err(RegistryUnavailable(format!(
                "{repository} answered {}",
                response.status()
            )));
        }
        let list: TagList = response
            .json()
            .await
            .map_err(|error| RegistryUnavailable(format!("{repository}: {error}")))?;

        Ok(list.tags.unwrap_or_default())
    }

    async fn list(
        &self,
        url: Url,
        token: Option<&str>,
    ) -> Result<reqwest::Response, RegistryUnavailable> {
        let mut request = self.client.get(url).query(&[("n", PAGE_SIZE)]);
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        request
            .send_traced(Peer::External)
            .await
            .map_err(|error| RegistryUnavailable(error.to_string()))
    }

    /// The anonymous pull token the registry's challenge points at: the
    /// standard registry token flow, which public images on ghcr.io and
    /// Docker Hub both answer.
    async fn token(&self, refused: &reqwest::Response) -> Result<String, RegistryUnavailable> {
        let challenge = refused
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok())
            .and_then(parse_challenge)
            .ok_or_else(|| {
                RegistryUnavailable("the registry asked for credentials it did not describe".into())
            })?;

        let mut url = Url::parse(&challenge.realm)
            .map_err(|error| RegistryUnavailable(format!("token realm: {error}")))?;
        {
            let mut query = url.query_pairs_mut();
            if let Some(service) = &challenge.service {
                query.append_pair("service", service);
            }
            if let Some(scope) = &challenge.scope {
                query.append_pair("scope", scope);
            }
        }

        let response = self
            .client
            .get(url)
            .send_traced(Peer::External)
            .await
            .map_err(|error| RegistryUnavailable(error.to_string()))?;
        if !response.status().is_success() {
            return Err(RegistryUnavailable(format!(
                "the token endpoint answered {}",
                response.status()
            )));
        }
        response
            .json::<Token>()
            .await
            .map(|token| token.token)
            .map_err(|error| RegistryUnavailable(format!("token: {error}")))
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Challenge {
    realm: String,
    service: Option<String>,
    scope: Option<String>,
}

fn parse_challenge(header: &str) -> Option<Challenge> {
    let params = header.trim().strip_prefix("Bearer ")?;
    let mut realm = None;
    let mut service = None;
    let mut scope = None;

    for part in params.split(',') {
        let (key, value) = part.trim().split_once('=')?;
        let value = value.trim().trim_matches('"').to_string();
        match key.trim() {
            "realm" => realm = Some(value),
            "service" => service = Some(value),
            "scope" => scope = Some(value),
            _ => {}
        }
    }

    Some(Challenge {
        realm: realm?,
        service,
        scope,
    })
}

/// The versions every tag set carries, newest first. Tags that are not a
/// version (`latest`, `sha-…`, `0.1`) are not ones an upgrade can name.
pub fn common_versions(tag_sets: &[Vec<String>]) -> Vec<Version> {
    let mut sets = tag_sets.iter().map(|tags| {
        tags.iter()
            .filter_map(|tag| Version::parse(tag).ok())
            .collect::<BTreeSet<_>>()
    });
    let Some(first) = sets.next() else {
        return Vec::new();
    };
    let common = sets.fold(first, |kept, next| {
        kept.intersection(&next).cloned().collect()
    });

    common.into_iter().rev().collect()
}

/// The published versions an upgrade may target: at or above the minimum a
/// data plane must run to receive an upgrade, since an older release cannot
/// receive the next one either.
pub fn releasable(published: &[Version], minimum: &Version) -> Vec<Version> {
    published
        .iter()
        .filter(|version| *version >= minimum)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use axum::{
        Json, Router,
        extract::{Path, State},
        http::{HeaderMap, HeaderValue},
        response::{IntoResponse, Response},
        routing::get,
    };
    use serde_json::json;

    use super::*;

    fn tags(list: &[&str]) -> Vec<String> {
        list.iter().map(|tag| tag.to_string()).collect()
    }

    fn versions(list: &[&str]) -> Vec<Version> {
        list.iter().map(|v| Version::parse(v).unwrap()).collect()
    }

    #[test]
    fn only_versions_all_three_images_carry_are_kept_newest_first() {
        let common = common_versions(&[
            tags(&["0.0.2", "0.0.3", "0.0.10", "latest", "sha-abc"]),
            tags(&["0.0.3", "0.0.10", "0.0.2"]),
            tags(&["0.0.10", "0.0.3", "0.0"]),
        ]);

        assert_eq!(common, versions(&["0.0.10", "0.0.3"]));
    }

    #[test]
    fn no_tag_sets_means_no_version() {
        assert!(common_versions(&[]).is_empty());
    }

    #[test]
    fn versions_below_the_minimum_are_not_offered() {
        let published = versions(&["0.1.0", "0.0.3", "0.0.2", "0.0.1"]);

        assert_eq!(
            releasable(&published, &Version::new(0, 0, 2)),
            versions(&["0.1.0", "0.0.3", "0.0.2"])
        );
    }

    #[test]
    fn a_registry_challenge_is_read() {
        assert_eq!(
            parse_challenge(
                r#"Bearer realm="https://ghcr.io/token",service="ghcr.io",scope="repository:autharie/autharie-operator:pull""#
            ),
            Some(Challenge {
                realm: "https://ghcr.io/token".into(),
                service: Some("ghcr.io".into()),
                scope: Some("repository:autharie/autharie-operator:pull".into()),
            })
        );
        assert_eq!(parse_challenge("Basic realm=\"x\""), None);
        assert_eq!(parse_challenge("Bearer service=\"ghcr.io\""), None);
    }

    #[derive(Clone)]
    struct Registry {
        base: String,
        listed: Arc<AtomicUsize>,
    }

    async fn list(
        State(registry): State<Registry>,
        Path((_, image)): Path<(String, String)>,
        headers: HeaderMap,
    ) -> Response {
        if headers.get(header::AUTHORIZATION) != Some(&HeaderValue::from_static("Bearer anon")) {
            let challenge = format!(
                r#"Bearer realm="{}/token",service="test",scope="repository:acme/{image}:pull""#,
                registry.base
            );
            return (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, challenge)],
            )
                .into_response();
        }
        registry.listed.fetch_add(1, Ordering::SeqCst);
        let tags = match image.as_str() {
            "app-operator" => json!(["0.0.2", "0.0.3", "sha-1"]),
            "app-herald" => json!(["0.0.2", "0.0.3"]),
            _ => json!(["0.0.3"]),
        };
        Json(json!({ "name": image, "tags": tags })).into_response()
    }

    async fn serve() -> Registry {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let registry = Registry {
            base: format!("http://{}", listener.local_addr().unwrap()),
            listed: Arc::new(AtomicUsize::new(0)),
        };
        let app = Router::new()
            .route("/token", get(|| async { Json(json!({ "token": "anon" })) }))
            .route("/v2/{org}/{image}/tags/list", get(list))
            .with_state(registry.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        registry
    }

    #[tokio::test]
    async fn the_registry_is_asked_with_the_token_its_challenge_names_and_answers_are_kept() {
        let registry = serve().await;
        let releases = DataplaneReleases::new(Url::parse(&registry.base).unwrap(), "acme/app");

        let first = releases.published().await.unwrap();
        let second = releases.published().await.unwrap();

        assert_eq!(first, versions(&["0.0.3"]));
        assert_eq!(second, first);
        assert_eq!(registry.listed.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn an_unreachable_registry_is_reported() {
        let releases =
            DataplaneReleases::new(Url::parse("http://127.0.0.1:1").unwrap(), "acme/app");

        assert!(releases.published().await.is_err());
    }

    #[test]
    fn no_registry_configured_means_no_list() {
        let args = DataPlaneArgs {
            release_registry: " ".into(),
            ..DataPlaneArgs::default()
        };

        assert!(DataplaneReleases::from_args(&args).is_none());
    }
}
