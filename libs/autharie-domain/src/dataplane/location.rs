use std::future::Future;

use autharie_auth::Identity;
use chrono::Utc;
use serde_json::json;

use crate::{
    CoreError,
    audit::{
        AuditChange,
        fleet::{
            FleetAuditAction, FleetAuditEntry, FleetAuditEntryId, FleetTarget,
            ports::FleetAuditRepository, service::fleet_actor,
        },
    },
    dataplane::{blueprint::ClusterBlueprint, cloud_provider::Provider, value_objects::Region},
    generate_uuid_v7,
    offers::Offer,
    platform::{PlatformRight, ports::PlatformPolicy},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformLocation {
    pub provider: Provider,
    pub region: Region,
    pub open: bool,
    pub max_clusters: Option<u32>,
}

impl PlatformLocation {
    pub fn name(&self) -> String {
        location_name(self.provider, &self.region)
    }

    fn state(&self) -> serde_json::Value {
        json!({ "open": self.open, "max_clusters": self.max_clusters })
    }
}

pub fn location_name(provider: Provider, region: &Region) -> String {
    format!("{provider}/{}", region.as_str())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocationUse {
    pub location: PlatformLocation,
    pub clusters_in_use: u32,
}

impl LocationUse {
    pub fn has_room(&self) -> bool {
        self.location
            .max_clusters
            .is_none_or(|cap| self.clusters_in_use < cap)
    }

    pub fn offers(&self, blueprint: ClusterBlueprint) -> bool {
        self.location.open && self.location.provider.can_build(blueprint)
    }
}

pub fn admit_build(
    found: Option<&LocationUse>,
    region: &Region,
    blueprint: ClusterBlueprint,
    offer: Offer,
) -> Result<(), CoreError> {
    match found {
        Some(location) if location.offers(blueprint) => {
            if location.has_room() {
                Ok(())
            } else {
                Err(CoreError::OfferOutOfStock { offer })
            }
        }
        _ => Err(CoreError::RegionNotBuildable {
            region: region.as_str().to_string(),
        }),
    }
}

#[cfg_attr(test, mockall::automock)]
pub trait PlatformLocationRepository: Send + Sync {
    fn list(&self) -> impl Future<Output = Result<Vec<LocationUse>, CoreError>> + Send;

    fn get(
        &self,
        provider: Provider,
        region: &Region,
    ) -> impl Future<Output = Result<Option<LocationUse>, CoreError>> + Send;

    fn upsert(
        &self,
        location: &PlatformLocation,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn delete(
        &self,
        provider: Provider,
        region: &Region,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn clusters_in_use(
        &self,
        provider: Provider,
        region: &Region,
    ) -> impl Future<Output = Result<u32, CoreError>> + Send;
}

pub trait PlatformLocationService: Send + Sync {
    fn list_locations(
        &self,
        identity: Identity,
    ) -> impl Future<Output = Result<Vec<LocationUse>, CoreError>> + Send;

    fn set_location(
        &self,
        identity: Identity,
        location: PlatformLocation,
    ) -> impl Future<Output = Result<LocationUse, CoreError>> + Send;

    fn remove_location(
        &self,
        identity: Identity,
        provider: Provider,
        region: Region,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}

pub struct PlatformLocationServiceImpl<R, P, F>
where
    R: PlatformLocationRepository,
    P: PlatformPolicy,
    F: FleetAuditRepository,
{
    locations: R,
    policy: P,
    fleet_audit: F,
}

impl<R, P, F> PlatformLocationServiceImpl<R, P, F>
where
    R: PlatformLocationRepository,
    P: PlatformPolicy,
    F: FleetAuditRepository,
{
    pub fn new(locations: R, policy: P, fleet_audit: F) -> Self {
        Self {
            locations,
            policy,
            fleet_audit,
        }
    }

    async fn record(
        &self,
        identity: &Identity,
        action: FleetAuditAction,
        provider: Provider,
        region: &Region,
        change: AuditChange,
    ) -> Result<(), CoreError> {
        self.fleet_audit
            .append(FleetAuditEntry::record(
                FleetAuditEntryId(generate_uuid_v7()),
                fleet_actor(identity),
                action,
                FleetTarget::Location {
                    provider,
                    region: region.clone(),
                },
                Some(change),
                Utc::now(),
            ))
            .await
    }
}

impl<R, P, F> PlatformLocationService for PlatformLocationServiceImpl<R, P, F>
where
    R: PlatformLocationRepository,
    P: PlatformPolicy,
    F: FleetAuditRepository,
{
    async fn list_locations(&self, identity: Identity) -> Result<Vec<LocationUse>, CoreError> {
        self.policy
            .require(identity, PlatformRight::ViewEstate)
            .await?;

        self.locations.list().await
    }

    async fn set_location(
        &self,
        identity: Identity,
        location: PlatformLocation,
    ) -> Result<LocationUse, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let before = self
            .locations
            .get(location.provider, &location.region)
            .await?
            .map_or_else(|| json!(null), |found| found.location.state());

        self.locations.upsert(&location).await?;
        self.record(
            &identity,
            FleetAuditAction::LocationSet,
            location.provider,
            &location.region,
            AuditChange::new(before, location.state())?,
        )
        .await?;

        Ok(LocationUse {
            clusters_in_use: self
                .locations
                .clusters_in_use(location.provider, &location.region)
                .await?,
            location,
        })
    }

    async fn remove_location(
        &self,
        identity: Identity,
        provider: Provider,
        region: Region,
    ) -> Result<(), CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let found = self
            .locations
            .get(provider, &region)
            .await?
            .ok_or_else(|| CoreError::LocationNotFound {
                location: location_name(provider, &region),
            })?;
        let clusters = self.locations.clusters_in_use(provider, &region).await?;
        if clusters > 0 {
            return Err(CoreError::LocationInUse {
                location: found.location.name(),
                clusters,
            });
        }

        self.locations.delete(provider, &region).await?;
        self.record(
            &identity,
            FleetAuditAction::LocationRemoved,
            provider,
            &region,
            AuditChange::new(found.location.state(), json!(null))?,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{audit::fleet::fixtures::Recording, platform::fixtures::Granting};

    fn caller() -> Identity {
        Identity::Client(autharie_auth::Client {
            id: "me".to_string(),
            client_id: "somebody".to_string(),
            roles: vec![],
            scopes: vec![],
            act: None,
        })
    }

    fn nl_ams(open: bool, max_clusters: Option<u32>) -> PlatformLocation {
        PlatformLocation {
            provider: Provider::Scaleway,
            region: Region::new("nl-ams"),
            open,
            max_clusters,
        }
    }

    fn in_use(location: PlatformLocation, clusters_in_use: u32) -> LocationUse {
        LocationUse {
            location,
            clusters_in_use,
        }
    }

    /// @spec-capacity-3
    #[test]
    fn a_location_with_no_cap_always_has_room() {
        assert!(in_use(nl_ams(true, None), 10_000).has_room());
    }

    /// @spec-capacity-1
    #[test]
    fn a_location_at_its_cap_has_no_room() {
        assert!(in_use(nl_ams(true, Some(2)), 1).has_room());
        assert!(!in_use(nl_ams(true, Some(2)), 2).has_room());
        assert!(!in_use(nl_ams(true, Some(2)), 3).has_room());
        assert!(!in_use(nl_ams(true, Some(0)), 0).has_room());
    }

    /// @spec-capacity-1
    #[test]
    fn a_full_location_refuses_a_build_as_out_of_stock() {
        let full = in_use(nl_ams(true, Some(2)), 2);

        let refused = admit_build(
            Some(&full),
            &Region::new("nl-ams"),
            ClusterBlueprint::Dev,
            Offer::Dev,
        );

        assert!(matches!(
            refused,
            Err(CoreError::OfferOutOfStock { offer: Offer::Dev })
        ));
    }

    /// @spec-capacity-2
    #[test]
    fn a_closed_or_unknown_location_is_not_buildable() {
        let closed = in_use(nl_ams(false, None), 0);
        let region = Region::new("nl-ams");

        for found in [Some(&closed), None] {
            let refused = admit_build(found, &region, ClusterBlueprint::Dev, Offer::Dev);

            assert!(matches!(
                refused,
                Err(CoreError::RegionNotBuildable { ref region }) if region == "nl-ams"
            ));
        }
    }

    /// @spec-capacity-3
    #[test]
    fn an_open_location_without_a_cap_admits_a_build() {
        let open = in_use(nl_ams(true, None), 500);

        assert!(
            admit_build(
                Some(&open),
                &Region::new("nl-ams"),
                ClusterBlueprint::Starter,
                Offer::Starter,
            )
            .is_ok()
        );
    }

    type Service = PlatformLocationServiceImpl<MockPlatformLocationRepository, Granting, Recording>;

    fn service(
        locations: MockPlatformLocationRepository,
        rights: Granting,
    ) -> (Service, Recording) {
        let fleet = Recording::new();

        (
            PlatformLocationServiceImpl::new(locations, rights, fleet.clone()),
            fleet,
        )
    }

    /// @spec-capacity-6
    #[tokio::test]
    async fn an_operator_sets_a_cap_and_the_change_is_audited() {
        let mut locations = MockPlatformLocationRepository::new();
        locations
            .expect_get()
            .returning(|_, _| Box::pin(async { Ok(Some(in_use(nl_ams(true, None), 3))) }));
        locations
            .expect_upsert()
            .times(1)
            .withf(|location| *location == nl_ams(true, Some(20)))
            .returning(|_| Box::pin(async { Ok(()) }));
        locations
            .expect_clusters_in_use()
            .returning(|_, _| Box::pin(async { Ok(3) }));
        let (service, fleet) = service(locations, Granting::only(PlatformRight::OperateFleet));

        let set = service
            .set_location(caller(), nl_ams(true, Some(20)))
            .await
            .expect("set");

        assert_eq!(set, in_use(nl_ams(true, Some(20)), 3));
        let entry = fleet.only();
        assert_eq!(entry.action, FleetAuditAction::LocationSet);
        assert_eq!(
            entry.target,
            FleetTarget::Location {
                provider: Provider::Scaleway,
                region: Region::new("nl-ams"),
            }
        );
        let change = entry.change.expect("a change");
        assert_eq!(change.after()["max_clusters"], 20);
        assert!(change.before()["max_clusters"].is_null());
    }

    /// @spec-capacity-6
    #[tokio::test]
    async fn a_cap_below_the_clusters_in_use_is_accepted_and_leaves_the_location_full() {
        let mut locations = MockPlatformLocationRepository::new();
        locations
            .expect_get()
            .returning(|_, _| Box::pin(async { Ok(None) }));
        locations
            .expect_upsert()
            .returning(|_| Box::pin(async { Ok(()) }));
        locations
            .expect_clusters_in_use()
            .returning(|_, _| Box::pin(async { Ok(5) }));
        let (service, _) = service(locations, Granting::everything());

        let set = service
            .set_location(caller(), nl_ams(true, Some(2)))
            .await
            .expect("accepted");

        assert!(!set.has_room());
    }

    /// @spec-capacity-6
    #[tokio::test]
    async fn setting_a_location_without_the_right_is_refused_and_writes_nothing() {
        let mut locations = MockPlatformLocationRepository::new();
        locations.expect_upsert().never();
        let (service, fleet) = service(locations, Granting::only(PlatformRight::ViewEstate));

        let refused = service
            .set_location(caller(), nl_ams(true, Some(20)))
            .await
            .expect_err("refused");

        assert!(matches!(
            refused,
            CoreError::MissingPlatformRight { ref right } if right == "operate_fleet"
        ));
        assert!(fleet.entries().is_empty());
    }

    /// @spec-capacity-6
    #[tokio::test]
    async fn listing_needs_view_estate() {
        let locations = MockPlatformLocationRepository::new();
        let (service, _) = service(locations, Granting::nothing());

        let refused = service.list_locations(caller()).await.expect_err("refused");

        assert!(matches!(refused, CoreError::MissingPlatformRight { .. }));
    }

    /// @spec-capacity-7
    #[tokio::test]
    async fn a_location_with_a_cluster_in_use_cannot_be_removed() {
        let mut locations = MockPlatformLocationRepository::new();
        locations
            .expect_get()
            .returning(|_, _| Box::pin(async { Ok(Some(in_use(nl_ams(true, None), 1))) }));
        locations
            .expect_clusters_in_use()
            .returning(|_, _| Box::pin(async { Ok(1) }));
        locations.expect_delete().never();
        let (service, fleet) = service(locations, Granting::everything());

        let refused = service
            .remove_location(caller(), Provider::Scaleway, Region::new("nl-ams"))
            .await
            .expect_err("in use");

        assert!(matches!(
            refused,
            CoreError::LocationInUse { clusters: 1, .. }
        ));
        assert!(fleet.entries().is_empty());
    }

    /// @spec-capacity-7
    #[tokio::test]
    async fn an_empty_location_is_removed_and_the_removal_audited() {
        let mut locations = MockPlatformLocationRepository::new();
        locations
            .expect_get()
            .returning(|_, _| Box::pin(async { Ok(Some(in_use(nl_ams(true, None), 0))) }));
        locations
            .expect_clusters_in_use()
            .returning(|_, _| Box::pin(async { Ok(0) }));
        locations
            .expect_delete()
            .times(1)
            .returning(|_, _| Box::pin(async { Ok(()) }));
        let (service, fleet) = service(locations, Granting::everything());

        service
            .remove_location(caller(), Provider::Scaleway, Region::new("nl-ams"))
            .await
            .expect("removed");

        assert_eq!(fleet.only().action, FleetAuditAction::LocationRemoved);
    }

    #[tokio::test]
    async fn removing_an_unknown_location_says_so() {
        let mut locations = MockPlatformLocationRepository::new();
        locations
            .expect_get()
            .returning(|_, _| Box::pin(async { Ok(None) }));
        let (service, _) = service(locations, Granting::everything());

        let refused = service
            .remove_location(caller(), Provider::Scaleway, Region::new("nl-ams"))
            .await
            .expect_err("unknown");

        assert!(matches!(refused, CoreError::LocationNotFound { .. }));
    }
}
