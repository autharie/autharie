use chrono::{DateTime, Utc};
use serde::Serialize;
use utoipa::ToSchema;

use crate::{
    CoreError,
    dataplane::{
        blueprint::ClusterBlueprint,
        cloud_provider::Provider,
        ports::DataPlaneRepository,
        value_objects::{DataPlaneMode, PlacementPolicy, PlacementRequest, Region},
    },
    offers::Offer,
    organisation::OrganisationId,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OfferLocation {
    pub provider: Provider,
    #[schema(value_type = String, example = "nl-ams")]
    pub region: Region,
    pub in_stock: bool,
}

pub async fn locations<D: DataPlaneRepository>(
    planes: &D,
    organisation_id: OrganisationId,
    offer: Offer,
    seen_since: DateTime<Utc>,
    platform_builds: bool,
) -> Result<Vec<OfferLocation>, CoreError> {
    if let Some(blueprint) = offer.blueprint() {
        return built_locations(planes, blueprint, platform_builds).await;
    }
    if offer.mode() != DataPlaneMode::Shared {
        return Ok(Vec::new());
    }

    let found = planes
        .shared_locations(PlacementRequest {
            region: None,
            organisation_id,
            mode: DataPlaneMode::Shared,
            resources: offer.resources(),
            blueprint: offer.shared_blueprint(),
            provider: None,
            policy: PlacementPolicy::default(),
            seen_since,
        })
        .await?;

    Ok(found
        .into_iter()
        .map(|location| OfferLocation {
            provider: location.provider,
            region: location.region,
            in_stock: location.has_room,
        })
        .collect())
}

async fn built_locations<D: DataPlaneRepository>(
    planes: &D,
    blueprint: ClusterBlueprint,
    platform_builds: bool,
) -> Result<Vec<OfferLocation>, CoreError> {
    if !platform_builds {
        return Ok(Vec::new());
    }

    Ok(planes
        .platform_locations()
        .await?
        .into_iter()
        .filter(|found| found.offers(blueprint))
        .map(|found| OfferLocation {
            provider: found.location.provider,
            in_stock: found.has_room(),
            region: found.location.region,
        })
        .collect())
}

pub fn in_stock(offer: Offer, locations: &[OfferLocation]) -> bool {
    let stocked_by_location = offer.mode() == DataPlaneMode::Shared || offer.blueprint().is_some();

    !stocked_by_location || locations.iter().any(|location| location.in_stock)
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::dataplane::{
        blueprint::ClusterBlueprint,
        location::{LocationUse, PlatformLocation},
        ports::MockDataPlaneRepository,
        value_objects::PlaneLocation,
    };

    fn organisation() -> OrganisationId {
        OrganisationId(Uuid::from_u128(7))
    }

    fn location(region: &str, has_room: bool) -> PlaneLocation {
        PlaneLocation {
            provider: Provider::Scaleway,
            region: Region::new(region),
            has_room,
        }
    }

    fn answering(found: Vec<PlaneLocation>) -> MockDataPlaneRepository {
        let mut planes = MockDataPlaneRepository::new();
        planes
            .expect_shared_locations()
            .times(1)
            .returning(move |_| {
                let found = found.clone();
                Box::pin(async move { Ok(found) })
            });
        planes
    }

    fn site(region: &str, open: bool, cap: Option<u32>, in_use: u32) -> LocationUse {
        LocationUse {
            location: PlatformLocation {
                provider: Provider::Scaleway,
                region: Region::new(region),
                open,
                max_clusters: cap,
            },
            clusters_in_use: in_use,
        }
    }

    fn holding(sites: Vec<LocationUse>) -> MockDataPlaneRepository {
        let mut planes = MockDataPlaneRepository::new();
        planes.expect_shared_locations().never();
        planes.expect_platform_locations().returning(move || {
            let sites = sites.clone();
            Box::pin(async move { Ok(sites) })
        });
        planes
    }

    async fn dev_locations(planes: &MockDataPlaneRepository) -> Vec<OfferLocation> {
        locations(planes, organisation(), Offer::Dev, Utc::now(), true)
            .await
            .unwrap()
    }

    fn summary(found: &[OfferLocation]) -> Vec<(&str, bool)> {
        found
            .iter()
            .map(|location| (location.region.as_str(), location.in_stock))
            .collect()
    }

    /// @spec-oplace-9
    /// @spec-capacity-3
    #[tokio::test]
    async fn starter_is_offered_in_every_open_location_and_in_stock_without_a_cap() {
        let planes = holding(vec![
            site("fr-par", true, None, 40),
            site("pl-waw", true, None, 0),
        ]);

        let found = locations(&planes, organisation(), Offer::Starter, Utc::now(), true)
            .await
            .unwrap();

        assert_eq!(summary(&found), vec![("fr-par", true), ("pl-waw", true)]);
        assert!(in_stock(Offer::Starter, &found));
    }

    /// @spec-capacity-1
    #[tokio::test]
    async fn a_location_at_its_cap_is_listed_without_room() {
        let planes = holding(vec![
            site("nl-ams", true, Some(2), 2),
            site("fr-par", true, None, 0),
        ]);

        let found = dev_locations(&planes).await;

        assert_eq!(summary(&found), vec![("nl-ams", false), ("fr-par", true)]);
        assert!(in_stock(Offer::Dev, &found));
    }

    /// @spec-capacity-2
    #[tokio::test]
    async fn a_closed_location_is_not_listed() {
        let planes = holding(vec![
            site("nl-ams", false, None, 0),
            site("fr-par", true, None, 0),
        ]);

        let found = dev_locations(&planes).await;

        assert_eq!(summary(&found), vec![("fr-par", true)]);
    }

    /// @spec-capacity-8
    #[tokio::test]
    async fn a_built_tier_is_out_of_stock_when_every_location_is_closed_or_full() {
        let planes = holding(vec![
            site("nl-ams", true, Some(1), 1),
            site("pl-waw", false, None, 0),
        ]);

        let found = dev_locations(&planes).await;

        assert!(!in_stock(Offer::Dev, &found));
    }

    #[tokio::test]
    async fn a_built_tier_has_no_location_where_the_platform_builds_nothing() {
        let planes = MockDataPlaneRepository::new();

        let found = locations(&planes, organisation(), Offer::Dev, Utc::now(), false)
            .await
            .unwrap();

        assert!(found.is_empty());
        assert!(!in_stock(Offer::Dev, &found));
    }

    #[tokio::test]
    async fn a_retired_dedicated_offer_has_no_location() {
        let planes = MockDataPlaneRepository::new();

        let found = locations(&planes, organisation(), Offer::Private, Utc::now(), true)
            .await
            .unwrap();

        assert!(found.is_empty());
        assert!(in_stock(Offer::Private, &found));
    }

    /// @spec-oplace-17
    #[tokio::test]
    async fn a_shared_offer_lists_each_region_with_its_own_stock() {
        let planes = answering(vec![location("fr-par", false), location("nl-ams", true)]);

        let found = locations(&planes, organisation(), Offer::Free, Utc::now(), true)
            .await
            .unwrap();

        assert_eq!(
            found
                .iter()
                .map(|location| (location.region.as_str(), location.in_stock))
                .collect::<Vec<_>>(),
            vec![("fr-par", false), ("nl-ams", true)]
        );
        assert!(in_stock(Offer::Free, &found));
    }

    /// @spec-oplace-8
    #[tokio::test]
    async fn a_shared_offer_asks_once_for_the_planes_of_its_blueprint_in_any_region() {
        let mut planes = MockDataPlaneRepository::new();
        planes
            .expect_shared_locations()
            .times(1)
            .withf(|request| {
                request.region.is_none()
                    && request.provider.is_none()
                    && request.mode == DataPlaneMode::Shared
                    && request.blueprint == Some(ClusterBlueprint::Launch)
                    && request.resources == Offer::Launch.resources()
                    && request.organisation_id == OrganisationId(Uuid::from_u128(7))
            })
            .returning(|_| Box::pin(async { Ok(vec![location("nl-ams", false)]) }));

        let found = locations(&planes, organisation(), Offer::Launch, Utc::now(), true)
            .await
            .unwrap();

        assert!(!in_stock(Offer::Launch, &found));
    }
}
