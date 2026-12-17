use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    dataplane::{
        cloud_provider::Provider,
        location::{
            LocationUse, PlatformLocation, PlatformLocationService, PlatformLocationServiceImpl,
        },
        value_objects::Region,
    },
};
use autharie_macros::transactional;

use crate::{AutharieService, policy::PlatformRightsPolicy};

impl PlatformLocationService for AutharieService {
    #[transactional(platform_location, fleet_audit)]
    async fn list_locations(&self, identity: Identity) -> Result<Vec<LocationUse>, CoreError> {
        PlatformLocationServiceImpl::new(
            platform_location_repository,
            PlatformRightsPolicy::new(),
            fleet_audit_repository,
        )
        .list_locations(identity)
        .await
    }

    #[transactional(platform_location, fleet_audit)]
    async fn set_location(
        &self,
        identity: Identity,
        location: PlatformLocation,
    ) -> Result<LocationUse, CoreError> {
        PlatformLocationServiceImpl::new(
            platform_location_repository,
            PlatformRightsPolicy::new(),
            fleet_audit_repository,
        )
        .set_location(identity, location)
        .await
    }

    #[transactional(platform_location, fleet_audit)]
    async fn remove_location(
        &self,
        identity: Identity,
        provider: Provider,
        region: Region,
    ) -> Result<(), CoreError> {
        PlatformLocationServiceImpl::new(
            platform_location_repository,
            PlatformRightsPolicy::new(),
            fleet_audit_repository,
        )
        .remove_location(identity, provider, region)
        .await
    }
}
