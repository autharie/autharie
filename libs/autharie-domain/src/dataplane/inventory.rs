use crate::{CoreError, dataplane::value_objects::DataPlaneId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    Cluster,
    NodePool,
    PrivateNetwork,
    PublicGateway,
    GatewayIp,
    GatewayNetwork,
    SecurityGroup,
    Subnet,
}

impl ResourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cluster => "cluster",
            Self::NodePool => "node_pool",
            Self::PrivateNetwork => "private_network",
            Self::PublicGateway => "public_gateway",
            Self::GatewayIp => "gateway_ip",
            Self::GatewayNetwork => "gateway_network",
            Self::SecurityGroup => "security_group",
            Self::Subnet => "subnet",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvisionedResource {
    pub kind: ResourceKind,
    pub provider_id: String,
}

/// What a provisioner created for a data plane, written before the next
/// step runs so that teardown works from the record rather than from what
/// the adapter believes it did.
#[cfg_attr(test, mockall::automock)]
pub trait ClusterInventory: Send + Sync {
    fn record(
        &self,
        data_plane_id: &DataPlaneId,
        resource: &ProvisionedResource,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn unreleased(
        &self,
        data_plane_id: &DataPlaneId,
    ) -> impl Future<Output = Result<Vec<ProvisionedResource>, CoreError>> + Send;

    fn mark_released(
        &self,
        data_plane_id: &DataPlaneId,
        resource: &ProvisionedResource,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_resource_kind_has_the_name_the_column_accepts() {
        let names = [
            (ResourceKind::Cluster, "cluster"),
            (ResourceKind::NodePool, "node_pool"),
            (ResourceKind::PrivateNetwork, "private_network"),
            (ResourceKind::PublicGateway, "public_gateway"),
            (ResourceKind::GatewayIp, "gateway_ip"),
            (ResourceKind::GatewayNetwork, "gateway_network"),
            (ResourceKind::SecurityGroup, "security_group"),
            (ResourceKind::Subnet, "subnet"),
        ];
        for (kind, name) in names {
            assert_eq!(kind.as_str(), name);
        }
    }
}
