use chrono::{DateTime, Utc};

use crate::{
    CoreError,
    dataplane::{
        ports::DataPlaneRepository,
        value_objects::{DataPlaneMode, PlacementPolicy, PlacementRequest},
    },
    offers::Offer,
    organisation::OrganisationId,
};

pub async fn in_stock<D: DataPlaneRepository>(
    planes: &D,
    organisation_id: OrganisationId,
    offer: Offer,
    seen_since: DateTime<Utc>,
) -> Result<bool, CoreError> {
    if offer.mode() != DataPlaneMode::Shared || offer.blueprint().is_some() {
        return Ok(true);
    }

    let plane = planes
        .find_available(PlacementRequest {
            region: None,
            organisation_id,
            mode: DataPlaneMode::Shared,
            resources: offer.resources(),
            blueprint: offer.shared_blueprint(),
            policy: PlacementPolicy::default(),
            seen_since,
        })
        .await?;

    Ok(plane.is_some())
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::dataplane::{
        blueprint::ClusterBlueprint,
        entities::DataPlane,
        ports::MockDataPlaneRepository,
        value_objects::{Capacity, DataPlaneAllocation, DataPlaneId, DataPlaneStatus, Region},
    };

    fn organisation() -> OrganisationId {
        OrganisationId(Uuid::from_u128(7))
    }

    fn plane() -> DataPlane {
        DataPlane {
            blueprint: None,
            egress_address: None,
            shape: None,
            pending_shape: None,
            reshape_failure: None,
            herald: None,
            id: DataPlaneId(Uuid::new_v4()),
            allocation: DataPlaneAllocation::Shared,
            region: Region::new("local"),
            status: DataPlaneStatus::Active,
            capacity: Capacity::new(5000, 10240, 10).unwrap(),
            last_seen_at: Some(Utc::now()),
            created_at: Utc::now(),
            operator_version: None,
            gateway_address: None,
            failure_reason: None,
        }
    }

    fn planes_answering(found: bool) -> MockDataPlaneRepository {
        let mut planes = MockDataPlaneRepository::new();
        planes
            .expect_find_available()
            .times(1)
            .returning(move |_| Box::pin(async move { Ok(found.then(plane)) }));
        planes
    }

    /// @spec-oplace-9
    #[tokio::test]
    async fn a_dedicated_offer_is_in_stock_without_asking_for_a_plane() {
        let mut planes = MockDataPlaneRepository::new();
        planes.expect_find_available().never();

        for offer in [Offer::Starter, Offer::Private] {
            assert!(
                in_stock(&planes, organisation(), offer, Utc::now())
                    .await
                    .unwrap()
            );
        }
    }

    /// @spec-oplace-8
    #[tokio::test]
    async fn a_shared_offer_asks_once_for_a_plane_of_its_blueprint_in_any_region() {
        let mut planes = MockDataPlaneRepository::new();
        planes
            .expect_find_available()
            .times(1)
            .withf(|request| {
                request.region.is_none()
                    && request.mode == DataPlaneMode::Shared
                    && request.blueprint == Some(ClusterBlueprint::Launch)
                    && request.resources == Offer::Launch.resources()
                    && request.organisation_id == OrganisationId(Uuid::from_u128(7))
            })
            .returning(|_| Box::pin(async { Ok(None) }));

        assert!(
            !in_stock(&planes, organisation(), Offer::Launch, Utc::now())
                .await
                .unwrap()
        );
    }

    /// @spec-oplace-8
    #[tokio::test]
    async fn a_shared_offer_is_in_stock_when_a_plane_has_room() {
        let planes = planes_answering(true);

        assert!(
            in_stock(&planes, organisation(), Offer::Free, Utc::now())
                .await
                .unwrap()
        );
    }
}
