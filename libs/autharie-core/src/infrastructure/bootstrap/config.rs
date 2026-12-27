use std::{fmt, net::IpAddr, path::PathBuf, time::Duration};

use autharie_domain::dataplane::{credential::SecretString, provisioner::ProvisionError};
use reqwest::Url;
use serde_json::{Value, json};

pub const DEFAULT_CHART: &str = "oci://ghcr.io/autharie/charts/autharie-dataplane";

pub const CLOUDNATIVE_PG_VERSION: &str = "0.29.1";
pub const KEDA_VERSION: &str = "2.21.0";
pub const ENVOY_GATEWAY_VERSION: &str = "v1.9.2";

#[derive(Debug, Clone, PartialEq)]
pub struct HelmRelease {
    pub release: String,
    pub chart: String,
    pub repo: Option<String>,
    pub version: String,
    pub namespace: String,
    pub values: Value,
}

impl HelmRelease {
    pub fn new(
        release: impl Into<String>,
        chart: impl Into<String>,
        repo: Option<&str>,
        version: impl Into<String>,
        namespace: impl Into<String>,
    ) -> Self {
        Self {
            release: release.into(),
            chart: chart.into(),
            repo: repo.map(str::to_string),
            version: version.into(),
            namespace: namespace.into(),
            values: json!({}),
        }
    }
}

pub fn default_prerequisites() -> Vec<HelmRelease> {
    vec![
        HelmRelease::new(
            "cnpg",
            "cloudnative-pg",
            Some("https://cloudnative-pg.github.io/charts"),
            CLOUDNATIVE_PG_VERSION,
            "cnpg-system",
        ),
        HelmRelease::new(
            "keda",
            "keda",
            Some("https://kedacore.github.io/charts"),
            KEDA_VERSION,
            "keda",
        ),
        HelmRelease::new(
            "eg",
            "oci://docker.io/envoyproxy/gateway-helm",
            None,
            ENVOY_GATEWAY_VERSION,
            "envoy-gateway-system",
        ),
    ]
}

#[derive(Clone)]
pub struct ArchiveStore {
    pub endpoint: Option<String>,
    pub region: String,
    pub access_key_id: String,
    pub secret_access_key: SecretString,
}

impl ArchiveStore {
    /// Refuses an endpoint only the control plane's own cluster can resolve.
    /// The built cluster archives to it from another network, and a database
    /// that cannot archive keeps its WAL until the disk is full.
    ///
    /// No endpoint means AWS elsewhere. It is refused here because a forgotten
    /// setting looks the same, and AWS has endpoints that can be written down.
    pub(super) fn reachable_from_a_built_cluster(&self) -> Result<(), ProvisionError> {
        let refuse = |reason| Err(ProvisionError::ArchivesUnreachable(reason));

        let endpoint = self.endpoint.as_deref().unwrap_or_default().trim();
        if endpoint.is_empty() {
            return refuse("this installation has no object store endpoint");
        }
        let Some(host) = Url::parse(endpoint)
            .ok()
            .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        else {
            return refuse("the object store endpoint is not a URL");
        };

        let internal = match host.trim_matches(['[', ']']).parse::<IpAddr>() {
            Ok(address) => address.is_loopback() || address.is_unspecified(),
            Err(_) => {
                let name = host.trim_end_matches('.');
                !name.contains('.') || name.ends_with(".svc") || name.ends_with(".cluster.local")
            }
        };
        if internal {
            return refuse(
                "the object store endpoint only answers inside the control plane's own cluster",
            );
        }
        Ok(())
    }
}

impl fmt::Debug for ArchiveStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ArchiveStore")
            .field("endpoint", &self.endpoint)
            .field("region", &self.region)
            .field("access_key_id", &"[redacted]")
            .field("secret_access_key", &"[redacted]")
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct HelmConfig {
    pub chart: String,
    pub chart_version: Option<String>,
    pub prerequisites: Vec<HelmRelease>,
    pub control_plane_url: String,
    pub herald_issuer: String,
    pub image_registry: Option<String>,
    pub image_tag: Option<String>,
    pub archives: Option<ArchiveStore>,
    pub helm_binary: PathBuf,
    pub timeout: Duration,
}

impl HelmConfig {
    pub fn new(control_plane_url: impl Into<String>, herald_issuer: impl Into<String>) -> Self {
        Self {
            chart: DEFAULT_CHART.to_string(),
            chart_version: None,
            prerequisites: default_prerequisites(),
            control_plane_url: control_plane_url.into(),
            herald_issuer: herald_issuer.into(),
            image_registry: None,
            image_tag: None,
            archives: None,
            helm_binary: PathBuf::from("helm"),
            timeout: Duration::from_secs(600),
        }
    }
}
