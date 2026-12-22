use autharie_domain::{
    CoreError,
    dataplane::{
        blueprint::ClusterBlueprint,
        cloud_provider::Provider,
        entities::DataPlane,
        location::{PlatformLocation, PlatformLocationRepository, admit_build, location_name},
        ports::DataPlaneRepository,
        shape::ClusterShape,
        value_objects::{Capacity, DataPlaneAllocation, DataPlaneId, DataPlaneStatus, Region},
    },
    offers::Offer,
};
use autharie_persistence::{SharedTx, in_scratch_tx, with_tx};
use autharie_postgres::dataplane::{
    PostgresDataPlaneRepository, PostgresPlatformLocationRepository,
};
use uuid::Uuid;

mod support;
use support::pool;

fn db_error(e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: e.to_string(),
    }
}

fn region_of(name: &str) -> Region {
    Region::new(name.to_string())
}

fn location(region: &Region, open: bool, max_clusters: Option<u32>) -> PlatformLocation {
    PlatformLocation {
        provider: Provider::Scaleway,
        region: region.clone(),
        open,
        max_clusters,
    }
}

fn a_built_plane(region: &Region, status: DataPlaneStatus) -> DataPlane {
    DataPlane {
        status,
        ..DataPlane::to_build(
            DataPlaneAllocation::Shared,
            region.clone(),
            Capacity::new(1, 1, 1).expect("non-zero capacity"),
            ClusterBlueprint::Launch,
            ClusterShape::new("DEV1-M", 1, 1, 20).expect("a shape"),
        )
    }
}

async fn holding_resource(
    tx: &SharedTx<'_>,
    plane: DataPlaneId,
    released: bool,
) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO cluster_inventory (data_plane_id, kind, provider_id, released_at) \
         VALUES ($1, 'node_pool', $2, CASE WHEN $3 THEN now() END)",
    )
    .bind(plane.0)
    .bind(Uuid::new_v4().to_string())
    .bind(released)
    .execute(&mut ***guard)
    .await
    .map_err(db_error)?;
    Ok(())
}

async fn release_resources(tx: &SharedTx<'_>, plane: DataPlaneId) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query("UPDATE cluster_inventory SET released_at = now() WHERE data_plane_id = $1")
        .bind(plane.0)
        .execute(&mut ***guard)
        .await
        .map_err(db_error)?;
    Ok(())
}

/// @spec-capacity-4
#[tokio::test]
async fn a_released_plane_no_longer_counts_and_a_provisioning_one_does() {
    let Some(pool) = pool().await else {
        return;
    };
    let region = region_of(&format!("capacity-count-{}", Uuid::new_v4()));

    let counted: Result<(u32, u32, u32, u32), CoreError> =
        in_scratch_tx(&pool, db_error, async |tx| {
            let planes = PostgresDataPlaneRepository::new(&tx);
            let locations = PostgresPlatformLocationRepository::new(&tx);
            locations.upsert(&location(&region, true, Some(2))).await?;
            let count = async || locations.clusters_in_use(Provider::Scaleway, &region).await;

            let empty = count().await?;

            let provisioning = a_built_plane(&region, DataPlaneStatus::Provisioning);
            planes.save(&provisioning).await?;
            let building = count().await?;

            let active = a_built_plane(&region, DataPlaneStatus::Active);
            planes.save(&active).await?;
            holding_resource(&tx, active.id, false).await?;
            let holding = count().await?;

            release_resources(&tx, active.id).await?;
            let released = count().await?;

            Ok((empty, building, holding, released))
        })
        .await;

    let (empty, building, holding, released) = counted.expect("the transaction committed");
    assert_eq!(empty, 0);
    assert_eq!(building, 1, "a plane still provisioning counts");
    assert_eq!(holding, 2, "unreleased inventory counts");
    assert_eq!(released, 1, "released inventory no longer counts");
}

#[tokio::test]
async fn the_location_listing_counts_per_location_and_ignores_other_regions() {
    let Some(pool) = pool().await else {
        return;
    };
    let here = region_of(&format!("capacity-here-{}", Uuid::new_v4()));
    let there = region_of(&format!("capacity-there-{}", Uuid::new_v4()));

    let listed = in_scratch_tx(&pool, db_error, async |tx| {
        let planes = PostgresDataPlaneRepository::new(&tx);
        let locations = PostgresPlatformLocationRepository::new(&tx);
        locations.upsert(&location(&here, true, Some(1))).await?;
        locations.upsert(&location(&there, false, None)).await?;
        planes
            .save(&a_built_plane(&here, DataPlaneStatus::Provisioning))
            .await?;

        Ok::<_, CoreError>((
            planes.location_use(Provider::Scaleway, &here).await?,
            planes.location_use(Provider::Scaleway, &there).await?,
            planes
                .location_use(Provider::Scaleway, &region_of("capacity-unknown"))
                .await?,
            planes.platform_locations().await?.len(),
        ))
    })
    .await
    .expect("the transaction committed");

    let (here_use, there_use, unknown, total) = listed;
    let here_use = here_use.expect("a row");
    assert_eq!(here_use.clusters_in_use, 1);
    assert!(!here_use.has_room());
    let there_use = there_use.expect("a row");
    assert_eq!(there_use.clusters_in_use, 0);
    assert!(!there_use.location.open);
    assert!(unknown.is_none());
    assert!(total >= 4, "the seeded locations are listed too");
}

#[tokio::test]
async fn the_seeded_locations_are_open_and_uncapped() {
    let Some(pool) = pool().await else {
        return;
    };

    let seeded = in_scratch_tx(&pool, db_error, async |tx| {
        PostgresPlatformLocationRepository::new(&tx).list().await
    })
    .await
    .expect("listed");

    for region in ["fr-par", "nl-ams", "pl-waw", "it-mil"] {
        let found = seeded
            .iter()
            .find(|found| found.location.region.as_str() == region)
            .unwrap_or_else(|| panic!("{region} is seeded"));
        assert!(found.location.open);
        assert_eq!(found.location.max_clusters, None);
    }
}

#[tokio::test]
async fn a_location_is_replaced_and_deleted() {
    let Some(pool) = pool().await else {
        return;
    };
    let region = region_of(&format!("capacity-crud-{}", Uuid::new_v4()));

    let steps = in_scratch_tx(&pool, db_error, async |tx| {
        let locations = PostgresPlatformLocationRepository::new(&tx);
        locations.upsert(&location(&region, true, None)).await?;
        locations
            .upsert(&location(&region, false, Some(20)))
            .await?;
        let replaced = locations.get(Provider::Scaleway, &region).await?;
        locations.delete(Provider::Scaleway, &region).await?;
        let deleted = locations.get(Provider::Scaleway, &region).await?;

        Ok::<_, CoreError>((replaced, deleted))
    })
    .await
    .expect("the transaction committed");

    let replaced = steps.0.expect("a row").location;
    assert!(!replaced.open);
    assert_eq!(replaced.max_clusters, Some(20));
    assert!(steps.1.is_none());
}

async fn place_one(
    pool: sqlx::PgPool,
    region: Region,
    pause: std::time::Duration,
) -> Result<bool, CoreError> {
    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        let planes = PostgresDataPlaneRepository::new(&tx);
        let found = planes.location_use(Provider::Scaleway, &region).await?;
        let admitted = admit_build(
            found.as_ref(),
            &region,
            ClusterBlueprint::Launch,
            Offer::Launch,
        );
        tokio::time::sleep(pause).await;
        if admitted.is_err() {
            return Ok(false);
        }
        planes
            .save(&a_built_plane(&region, DataPlaneStatus::Provisioning))
            .await?;
        Ok(true)
    })
    .await
}

/// @spec-capacity-5
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_creations_for_the_last_place_place_exactly_one() {
    // One connection each: on a shared one the second would wait for the connection, and the
    // lock would go untested.
    let (Some(pool), Some(other)) = (pool().await, pool().await) else {
        return;
    };
    let region = region_of(&format!("capacity-race-{}", Uuid::new_v4()));
    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresPlatformLocationRepository::new(&tx)
            .upsert(&location(&region, true, Some(1)))
            .await
    })
    .await
    .expect("the location is stored");

    let pause = std::time::Duration::from_millis(300);
    let first = tokio::spawn(place_one(pool.clone(), region.clone(), pause));
    let second = tokio::spawn(place_one(other, region.clone(), pause));
    let placed = [
        first.await.expect("joined").expect("ran"),
        second.await.expect("joined").expect("ran"),
    ];

    let held: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM data_planes WHERE region = $1")
        .bind(region.as_str())
        .fetch_one(&pool)
        .await
        .expect("counted");
    sqlx::query("DELETE FROM data_planes WHERE region = $1")
        .bind(region.as_str())
        .execute(&pool)
        .await
        .expect("cleaned");
    sqlx::query("DELETE FROM platform_locations WHERE region = $1")
        .bind(region.as_str())
        .execute(&pool)
        .await
        .expect("cleaned");

    assert_eq!(
        placed.iter().filter(|placed| **placed).count(),
        1,
        "{placed:?} in {}",
        location_name(Provider::Scaleway, &region)
    );
    assert_eq!(held, 1);
}
