use std::{fmt, time::Duration};

use autharie_domain::dataplane::credential::SecretString;

pub const DEFAULT_BASE_URL: &str = "https://api.scaleway.com";

const GIB: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct ScalewayConfig {
    pub base_url: String,
    pub request_timeout: Duration,
    pub connect_timeout: Duration,
    /// The pause before a request is sent again. It doubles each time.
    pub retry_delay: Duration,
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
            retry_delay: Duration::from_secs(1),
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

#[derive(Debug, Clone)]
pub struct PlatformClusters {
    pub account: PlatformAccount,
    pub gateway_type: Option<String>,
}

impl PlatformClusters {
    pub fn new(account: PlatformAccount) -> Self {
        Self {
            account,
            gateway_type: None,
        }
    }
}
