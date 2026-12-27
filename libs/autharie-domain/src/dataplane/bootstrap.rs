use crate::{
    CoreError,
    dataplane::{
        blueprint::ClusterBlueprint,
        cloud_provider::Provider,
        credential::SecretString,
        herald_identity::HeraldBinding,
        value_objects::{DataPlaneId, Region},
    },
    organisation::OrganisationId,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootstrapTarget {
    Platform {
        provider: Provider,
        blueprint: ClusterBlueprint,
    },
    Customer,
}

pub struct BootstrapRequest {
    pub data_plane_id: DataPlaneId,
    pub owner: Option<OrganisationId>,
    pub region: Region,
    pub kubeconfig: SecretString,
    pub target: BootstrapTarget,
}

#[cfg_attr(test, mockall::automock)]
pub trait ClusterBootstrapper: Send + Sync {
    /// Refuses a target `bootstrap` would refuse. A provisioner asks before it
    /// creates anything the provider bills.
    fn check(&self, target: BootstrapTarget) -> Result<(), CoreError>;

    fn bootstrap(
        &self,
        request: BootstrapRequest,
    ) -> impl Future<Output = Result<HeraldBinding, CoreError>> + Send;
}
