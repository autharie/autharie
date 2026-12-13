use chrono::{DateTime, Utc};
use serde::Serialize;
use utoipa::ToSchema;

use crate::{
    CoreError,
    dataplane::{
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
    platform_regions: &[Region],
) -> Result<Vec<OfferLocation>, CoreError> {
    if offer.blueprint().is_some() {
        return Ok(Provider::ALL
            .into_iter()
            .flat_map(|provider| {
                platform_regions.iter().map(move |region| OfferLocation {
                    provider,
                    region: region.clone(),
                    in_stock: true,
                })
            })
            .collect());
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

pub fn in_stock(offer: Offer, locations: &[OfferLocation]) -> bool {
    offer.mode() != DataPlaneMode::Shared
        || offer.blueprint().is_some()
        || locations.iter().any(|location| location.in_stock)
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::dataplane::{
        blueprint::ClusterBlueprint, ports::MockDataPlaneRepository, value_objects::PlaneLocation,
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

    /// @spec-oplace-9
    #[tokio::test]
    async fn starter_is_offered_in_every_region_the_platform_builds_in_and_always_in_stock() {
        let mut planes = MockDataPlaneRepository::new();
        planes.expect_shared_locations().never();
        let regions = [Region::new("fr-par"), Region::new("pl-waw")];

        let found = locations(
            &planes,
            organisation(),
            Offer::Starter,
            Utc::now(),
            &regions,
        )
        .await
        .unwrap();

        assert_eq!(
            found
                .iter()
                .map(|location| (location.region.as_str(), location.in_stock))
                .collect::<Vec<_>>(),
            vec![("fr-par", true), ("pl-waw", true)]
        );
        assert!(in_stock(Offer::Starter, &[]));
    }

    #[tokio::test]
    async fn a_retired_dedicated_offer_has_no_location() {
        let planes = MockDataPlaneRepository::new();

        let found = locations(&planes, organisation(), Offer::Private, Utc::now(), &[])
            .await
            .unwrap();

        assert!(found.is_empty());
        assert!(in_stock(Offer::Private, &found));
    }

    /// @spec-oplace-17
    #[tokio::test]
    async fn a_shared_offer_lists_each_region_with_its_own_stock() {
        let planes = answering(vec![location("fr-par", false), location("nl-ams", true)]);

        let found = locations(&planes, organisation(), Offer::Free, Utc::now(), &[])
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

        let found = locations(&planes, organisation(), Offer::Launch, Utc::now(), &[])
            .await
            .unwrap();

        assert!(!in_stock(Offer::Launch, &found));
    }
}
