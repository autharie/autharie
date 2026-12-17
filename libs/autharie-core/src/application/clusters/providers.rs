use autharie_domain::{
    CoreError,
    dataplane::{
        cloud_provider::Provider,
        cluster_profile::ClusterProfile,
        ports::DataPlaneRepository,
        provisioner::{ClusterProvisioner, ProvisionRequest, ProvisionTarget, ProvisionedCluster},
        shape::ClusterShape,
        value_objects::{Capacity, DataPlaneId},
    },
};

use crate::infrastructure::pooled::PooledDataPlanes;

/// Which provider built a data plane, the one fact the dispatch below needs
/// from its record.
pub trait ProviderLookup: Send + Sync {
    fn provider_of(
        &self,
        id: &DataPlaneId,
    ) -> impl Future<Output = Result<Option<Provider>, CoreError>> + Send;
}

impl ProviderLookup for PooledDataPlanes {
    async fn provider_of(&self, id: &DataPlaneId) -> Result<Option<Provider>, CoreError> {
        Ok(self.find_by_id(id).await?.map(|plane| plane.provider))
    }
}

/// One provisioner per provider, chosen from the request for a build and
/// from the data plane's own record for everything after it.
pub struct PlatformProvisioners<S, O, R> {
    scaleway: S,
    ovh: Option<O>,
    data_planes: R,
}

impl<S, O, R> PlatformProvisioners<S, O, R>
where
    S: ClusterProvisioner,
    O: ClusterProvisioner,
    R: ProviderLookup,
{
    pub fn new(scaleway: S, ovh: Option<O>, data_planes: R) -> Self {
        Self {
            scaleway,
            ovh,
            data_planes,
        }
    }

    fn ovh(&self) -> Result<&O, CoreError> {
        self.ovh
            .as_ref()
            .ok_or_else(|| CoreError::ProvisioningUnavailable {
                reason: "OVHcloud clusters are not configured on this installation".to_string(),
            })
    }

    async fn provider_of(&self, id: &DataPlaneId) -> Result<Provider, CoreError> {
        Ok(self
            .data_planes
            .provider_of(id)
            .await?
            .unwrap_or(Provider::Scaleway))
    }
}

impl<S, O, R> ClusterProvisioner for PlatformProvisioners<S, O, R>
where
    S: ClusterProvisioner,
    O: ClusterProvisioner,
    R: ProviderLookup,
{
    async fn provision(&self, request: ProvisionRequest) -> Result<ProvisionedCluster, CoreError> {
        match request.target {
            ProvisionTarget::Platform {
                provider: Provider::Ovh,
                ..
            } => self.ovh()?.provision(request).await,
            _ => self.scaleway.provision(request).await,
        }
    }

    async fn deprovision(&self, id: &DataPlaneId) -> Result<(), CoreError> {
        match self.provider_of(id).await? {
            Provider::Ovh => self.ovh()?.deprovision(id).await,
            Provider::Scaleway => self.scaleway.deprovision(id).await,
        }
    }

    async fn resize(&self, id: &DataPlaneId, profile: &ClusterProfile) -> Result<(), CoreError> {
        match self.provider_of(id).await? {
            Provider::Ovh => self.ovh()?.resize(id, profile).await,
            Provider::Scaleway => self.scaleway.resize(id, profile).await,
        }
    }

    async fn reshape(&self, id: &DataPlaneId, shape: &ClusterShape) -> Result<Capacity, CoreError> {
        match self.provider_of(id).await? {
            Provider::Ovh => self.ovh()?.reshape(id, shape).await,
            Provider::Scaleway => self.scaleway.reshape(id, shape).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use autharie_domain::dataplane::{
        blueprint::ClusterBlueprint,
        value_objects::{DeploymentResources, Region},
    };

    use super::*;

    #[derive(Default)]
    struct Recording {
        calls: Mutex<Vec<&'static str>>,
    }

    impl Recording {
        fn calls(&self) -> Vec<&'static str> {
            self.calls.lock().expect("lock").clone()
        }

        fn note(&self, call: &'static str) {
            self.calls.lock().expect("lock").push(call);
        }
    }

    fn refused() -> CoreError {
        CoreError::InternalError("recorded".to_string())
    }

    impl ClusterProvisioner for &Recording {
        async fn provision(&self, _: ProvisionRequest) -> Result<ProvisionedCluster, CoreError> {
            self.note("provision");
            Err(refused())
        }

        async fn deprovision(&self, _: &DataPlaneId) -> Result<(), CoreError> {
            self.note("deprovision");
            Ok(())
        }

        async fn resize(&self, _: &DataPlaneId, _: &ClusterProfile) -> Result<(), CoreError> {
            self.note("resize");
            Ok(())
        }

        async fn reshape(&self, _: &DataPlaneId, _: &ClusterShape) -> Result<Capacity, CoreError> {
            self.note("reshape");
            Err(refused())
        }
    }

    struct Planes(Option<Provider>);

    impl ProviderLookup for Planes {
        async fn provider_of(&self, _: &DataPlaneId) -> Result<Option<Provider>, CoreError> {
            Ok(self.0)
        }
    }

    fn request(provider: Provider) -> ProvisionRequest {
        ProvisionRequest {
            data_plane_id: DataPlaneId(uuid::Uuid::new_v4()),
            owner: None,
            region: Region::new("GRA11"),
            minimum: DeploymentResources::DEFAULT,
            target: ProvisionTarget::Platform {
                provider,
                blueprint: ClusterBlueprint::Dev,
                shape: ClusterShape::new("d2-4", 1, 1, 20).expect("a shape"),
            },
        }
    }

    #[tokio::test]
    async fn a_build_goes_to_the_provider_the_request_names() {
        let scaleway = Recording::default();
        let ovh = Recording::default();
        let provisioners = PlatformProvisioners::new(&scaleway, Some(&ovh), Planes(None));

        let _ = provisioners.provision(request(Provider::Ovh)).await;
        let _ = provisioners.provision(request(Provider::Scaleway)).await;

        assert_eq!(scaleway.calls(), vec!["provision"]);
        assert_eq!(ovh.calls(), vec!["provision"]);
    }

    /// @spec-ovhdev-6
    #[tokio::test]
    async fn an_ovh_build_without_ovh_configured_is_refused_and_calls_nothing() {
        let scaleway = Recording::default();
        let provisioners = PlatformProvisioners::new(&scaleway, None::<&Recording>, Planes(None));

        let outcome = provisioners.provision(request(Provider::Ovh)).await;

        assert!(matches!(
            outcome,
            Err(CoreError::ProvisioningUnavailable { .. })
        ));
        assert!(scaleway.calls().is_empty());
    }

    #[tokio::test]
    async fn a_teardown_goes_to_the_provider_that_built_the_plane() {
        let scaleway = Recording::default();
        let ovh = Recording::default();
        let provisioners =
            PlatformProvisioners::new(&scaleway, Some(&ovh), Planes(Some(Provider::Ovh)));

        provisioners
            .deprovision(&DataPlaneId(uuid::Uuid::new_v4()))
            .await
            .expect("torn down");

        assert!(scaleway.calls().is_empty());
        assert_eq!(ovh.calls(), vec!["deprovision"]);
    }

    #[tokio::test]
    async fn a_plane_with_no_record_is_left_to_scaleway() {
        let scaleway = Recording::default();
        let ovh = Recording::default();
        let provisioners = PlatformProvisioners::new(&scaleway, Some(&ovh), Planes(None));

        provisioners
            .deprovision(&DataPlaneId(uuid::Uuid::new_v4()))
            .await
            .expect("torn down");

        assert_eq!(scaleway.calls(), vec!["deprovision"]);
        assert!(ovh.calls().is_empty());
    }
}
