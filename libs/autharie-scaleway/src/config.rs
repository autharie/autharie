use std::{fmt, time::Duration};

use autharie_domain::dataplane::{blueprint::ClusterBlueprint, credential::SecretString};

pub const DEFAULT_BASE_URL: &str = "https://api.scaleway.com";

const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct ScalewayConfig {
    pub base_url: String,
    pub request_timeout: Duration,
    pub connect_timeout: Duration,
    pub poll_interval: Duration,
    pub poll_attempts: u32,
    pub zone_index: u8,
    pub kubernetes_version: Option<String>,
    pub cni: String,
    pub min_node_memory_bytes: u64,
    pub platform: Option<PlatformClusters>,
}

impl Default for ScalewayConfig {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_BASE_URL.to_string(),
            request_timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(5),
            poll_interval: Duration::from_secs(15),
            poll_attempts: 80,
            zone_index: 1,
            kubernetes_version: None,
            cni: "cilium".to_string(),
            min_node_memory_bytes: 4 * GIB,
            platform: None,
        }
    }
}

#[derive(Clone)]
pub struct PlatformAccount {
    pub secret_key: SecretString,
    pub project_id: String,
}

impl PlatformAccount {
    pub fn new(secret_key: impl Into<String>, project_id: impl Into<String>) -> Self {
        Self {
            secret_key: SecretString::new(secret_key),
            project_id: project_id.into(),
        }
    }
}

impl fmt::Debug for PlatformAccount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformAccount")
            .field("secret_key", &format_args!("[redacted]"))
            .field("project_id", &self.project_id)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClusterShape {
    pub node_type: String,
    pub min_nodes: u32,
    pub max_nodes: u32,
    pub autoscaling: bool,
    pub storage_gib: u32,
}

impl ClusterShape {
    pub fn launch() -> Self {
        Self {
            node_type: "DEV1-M".to_string(),
            min_nodes: 3,
            max_nodes: 10,
            autoscaling: true,
            storage_gib: 500,
        }
    }

    pub fn starter() -> Self {
        Self {
            node_type: "DEV1-M".to_string(),
            min_nodes: 2,
            max_nodes: 2,
            autoscaling: false,
            storage_gib: 40,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PlatformClusters {
    pub account: PlatformAccount,
    pub gateway_type: Option<String>,
    pub launch: ClusterShape,
    pub starter: ClusterShape,
}

impl PlatformClusters {
    pub fn new(account: PlatformAccount) -> Self {
        Self {
            account,
            gateway_type: None,
            launch: ClusterShape::launch(),
            starter: ClusterShape::starter(),
        }
    }

    pub fn shape(&self, blueprint: ClusterBlueprint) -> &ClusterShape {
        match blueprint {
            ClusterBlueprint::Launch => &self.launch,
            ClusterBlueprint::Starter => &self.starter,
        }
    }
}
