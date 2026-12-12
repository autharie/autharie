use std::sync::Arc;

use autharie_domain::{
    CoreError,
    dataplane::{
        shape::{NodeTypeOffer, PlatformNodeCatalog},
        value_objects::Region,
    },
};
use autharie_scaleway::{ScalewayConfig, ScalewayError, ScalewayPlatformCatalog};

#[derive(Clone, Default)]
pub enum PlatformCatalog {
    #[default]
    Unconfigured,
    Fixed(Vec<NodeTypeOffer>),
    Scaleway(Arc<ScalewayPlatformCatalog>),
}

impl PlatformCatalog {
    pub fn scaleway(config: ScalewayConfig) -> Result<Self, ScalewayError> {
        Ok(Self::Scaleway(Arc::new(ScalewayPlatformCatalog::new(
            config,
        )?)))
    }
}

impl PlatformNodeCatalog for PlatformCatalog {
    async fn node_types(&self, region: &Region) -> Result<Vec<NodeTypeOffer>, CoreError> {
        match self {
            Self::Unconfigured => Err(CoreError::ProvisioningUnavailable {
                reason: "platform clusters are not configured on this installation".to_string(),
            }),
            Self::Fixed(offers) => Ok(offers.clone()),
            Self::Scaleway(catalog) => catalog.node_types(region).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn without_platform_clusters_the_options_call_is_unavailable() {
        let refused = PlatformCatalog::Unconfigured
            .node_types(&Region::new("fr-par"))
            .await
            .expect_err("nothing configured");

        assert!(matches!(refused, CoreError::ProvisioningUnavailable { .. }));
    }
}
