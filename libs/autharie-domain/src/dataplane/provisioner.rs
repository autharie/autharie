use crate::{
    CoreError,
    dataplane::{
        blueprint::ClusterBlueprint,
        cloud_provider::Provider,
        cluster_profile::ClusterProfile,
        credential::CloudCredentialId,
        herald_identity::HeraldBinding,
        shape::ClusterShape,
        value_objects::{Capacity, DataPlaneId, DeploymentResources, Region},
    },
    deployments::DeploymentId,
    organisation::OrganisationId,
};

/// Creates the infrastructure a data plane runs on.
///
/// This is the one place the pull model reverses. Everywhere else the data
/// plane claims work from the control plane; here the control plane must act
/// on a cluster that does not exist yet, because an empty cluster has no
/// Herald in it to do the claiming.
#[cfg_attr(test, mockall::automock)]
pub trait ClusterProvisioner: Send + Sync {
    fn provision(
        &self,
        request: ProvisionRequest,
    ) -> impl Future<Output = Result<ProvisionedCluster, CoreError>> + Send;

    /// Releases the infrastructure. Must be idempotent: it is called on
    /// cleanup paths that cannot know whether a previous attempt got through.
    fn deprovision(&self, id: &DataPlaneId) -> impl Future<Output = Result<(), CoreError>> + Send;

    /// Moves an existing cluster to another profile, keeping the data plane.
    fn resize(
        &self,
        id: &DataPlaneId,
        profile: &ClusterProfile,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn reshape(
        &self,
        id: &DataPlaneId,
        shape: &ClusterShape,
    ) -> impl Future<Output = Result<Capacity, CoreError>> + Send;
}

pub struct ProvisionRequest {
    pub data_plane_id: DataPlaneId,
    pub owner: Option<OrganisationId>,
    pub region: Region,
    /// What the first deployment needs. A provisioner sizes the cluster to at
    /// least this, and is free to size it larger.
    pub minimum: DeploymentResources,
    pub target: ProvisionTarget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvisionedCluster {
    pub herald: HeraldBinding,
    pub capacity: Capacity,
    pub egress_address: Option<std::net::IpAddr>,
    pub gateway_address: Option<String>,
}

/// Whose infrastructure the cluster is made in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProvisionTarget {
    /// The platform's own account, building the cluster a blueprint names.
    Platform {
        provider: Provider,
        blueprint: ClusterBlueprint,
        shape: ClusterShape,
    },
    /// The customer's account. The adapter resolves the credential itself, so
    /// the secret never travels through the request.
    Customer {
        credential_id: CloudCredentialId,
        profile: ClusterProfile,
        deployment_id: DeploymentId,
    },
}

/// Why a cluster could not be created. Each one is the readable reason a
/// data plane shows when it ends `Failed`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProvisionError {
    #[error("the provider quota in this account does not allow this cluster")]
    QuotaExceeded,

    #[error("the provider cannot create clusters in this region")]
    RegionUnavailable,

    #[error("the node pool never became ready")]
    NodePoolNeverConverged,

    /// The provider took a new shape but the cluster did not finish moving to
    /// it. The shape has to be applied again: giving up here would leave the
    /// recorded size and the real one apart.
    #[error("the cluster is not fully reshaped yet: {reason}")]
    ReshapeUnfinished { reason: String },

    #[error("the provider rejected the credential")]
    CredentialRejected,

    /// Refused before the build: a cluster that cannot archive keeps every WAL
    /// file until its database runs out of disk.
    #[error("the cluster could not reach the backup archives: {0}")]
    ArchivesUnreachable(&'static str),

    /// What the provider refused, or which step it never finished, in words
    /// that carry no credential.
    #[error("{0}")]
    Provider(String),
}
