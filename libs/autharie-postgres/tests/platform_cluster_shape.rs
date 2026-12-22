use autharie_domain::{
    CoreError,
    dataplane::{
        blueprint::ClusterBlueprint,
        entities::DataPlane,
        ports::DataPlaneRepository,
        shape::ClusterShape,
        value_objects::{Capacity, DataPlaneAllocation, DataPlaneId, DataPlaneStatus, Region},
    },
};
use autharie_persistence::{SharedTx, in_scratch_tx};
use autharie_postgres::dataplane::PostgresDataPlaneRepository;
use uuid::Uuid;

mod support;
use support::pool;

const TEST_REGION: &str = "platform-cluster-shape-test";

fn db_error(e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: e.to_string(),
    }
}

fn a_shape(min_nodes: u32, max_nodes: u32) -> ClusterShape {
    ClusterShape::new("DEV1-M", min_nodes, max_nodes, 100).expect("a shape")
}

fn a_built_plane(status: DataPlaneStatus, shape: ClusterShape) -> DataPlane {
    DataPlane {
        status,
        ..DataPlane::to_build(
            DataPlaneAllocation::Shared,
            Region::new(TEST_REGION),
            Capacity::new(1, 1, 1).expect("non-zero capacity"),
            ClusterBlueprint::Launch,
            shape,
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

#[tokio::test]
async fn a_shape_and_a_pending_shape_survive_a_round_trip() {
    let Some(pool) = pool().await else {
        return;
    };

    let found: Result<DataPlane, CoreError> = in_scratch_tx(&pool, db_error, async |tx| {
        let planes = PostgresDataPlaneRepository::new(&tx);
        let mut plane = a_built_plane(DataPlaneStatus::Active, a_shape(1, 2));
        planes.save(&plane).await?;
        plane
            .request_reshape(a_shape(1, 3))
            .expect("an active plane takes a reshape");
        planes.save(&plane).await?;

        Ok(planes.find_by_id(&plane.id).await?.expect("the plane"))
    })
    .await;

    let found = found.expect("the transaction committed");
    assert_eq!(found.shape, Some(a_shape(1, 2)));
    assert_eq!(found.pending_shape, Some(a_shape(1, 3)));
    assert_eq!(found.reshape_failure, None);
}

#[tokio::test]
async fn a_plane_has_a_shape_exactly_when_it_has_a_blueprint() {
    let Some(pool) = pool().await else {
        return;
    };

    let without_shape: Result<(), CoreError> = in_scratch_tx(&pool, db_error, async |tx| {
        let mut plane = a_built_plane(DataPlaneStatus::Provisioning, a_shape(1, 2));
        plane.shape = None;
        PostgresDataPlaneRepository::new(&tx).save(&plane).await
    })
    .await;
    assert!(without_shape.is_err(), "a blueprint without a shape");

    let shape_without_blueprint: Result<(), CoreError> =
        in_scratch_tx(&pool, db_error, async |tx| {
            let mut plane = DataPlane::new(
                DataPlaneAllocation::Shared,
                Region::new(TEST_REGION),
                Capacity::new(1, 1, 1).expect("non-zero capacity"),
            );
            plane.shape = Some(a_shape(1, 2));
            PostgresDataPlaneRepository::new(&tx).save(&plane).await
        })
        .await;
    assert!(
        shape_without_blueprint.is_err(),
        "a shape without a blueprint"
    );
}

/// @spec-shape-6
#[tokio::test]
async fn a_disabled_plane_whose_resources_are_all_released_uses_no_nodes() {
    let Some(pool) = pool().await else {
        return;
    };

    let counted: Result<(u32, u32, u32), CoreError> = in_scratch_tx(&pool, db_error, async |tx| {
        let planes = PostgresDataPlaneRepository::new(&tx);
        let before = planes.nodes_in_use().await?;

        let plane = a_built_plane(DataPlaneStatus::Disabled, a_shape(1, 3));
        planes.save(&plane).await?;
        holding_resource(&tx, plane.id, true).await?;
        let released = planes.nodes_in_use().await?;

        holding_resource(&tx, plane.id, false).await?;
        let holding = planes.nodes_in_use().await?;

        Ok((before, released, holding))
    })
    .await;

    let (before, released, holding) = counted.expect("the transaction committed");
    assert_eq!(released, before, "nothing left to pay for");
    assert_eq!(holding, before + 3, "an unreleased resource still costs");
}

#[tokio::test]
async fn a_plane_still_provisioning_uses_its_largest_node_count() {
    let Some(pool) = pool().await else {
        return;
    };

    let counted: Result<(u32, u32), CoreError> = in_scratch_tx(&pool, db_error, async |tx| {
        let planes = PostgresDataPlaneRepository::new(&tx);
        let before = planes.nodes_in_use().await?;

        planes
            .save(&a_built_plane(DataPlaneStatus::Provisioning, a_shape(1, 2)))
            .await?;
        let provisioning = planes.nodes_in_use().await?;

        Ok((before, provisioning))
    })
    .await;

    let (before, provisioning) = counted.expect("the transaction committed");
    assert_eq!(provisioning, before + 2);
}

#[tokio::test]
async fn a_pending_shape_counts_with_the_larger_of_the_two_maxima() {
    let Some(pool) = pool().await else {
        return;
    };

    let counted: Result<(u32, u32, u32), CoreError> = in_scratch_tx(&pool, db_error, async |tx| {
        let planes = PostgresDataPlaneRepository::new(&tx);
        let before = planes.nodes_in_use().await?;

        let mut plane = a_built_plane(DataPlaneStatus::Active, a_shape(1, 2));
        planes.save(&plane).await?;
        holding_resource(&tx, plane.id, false).await?;
        let applied = planes.nodes_in_use().await?;

        plane.request_reshape(a_shape(1, 3)).expect("a reshape");
        planes.save(&plane).await?;
        let growing = planes.nodes_in_use().await?;

        plane.pending_shape = Some(a_shape(1, 1));
        planes.save(&plane).await?;
        let shrinking = planes.nodes_in_use().await?;

        Ok((applied - before, growing - before, shrinking - before))
    })
    .await;

    let (applied, growing, shrinking) = counted.expect("the transaction committed");
    assert_eq!(applied, 2);
    assert_eq!(growing, 3);
    assert_eq!(shrinking, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_checks_of_the_fleet_cap_never_run_at_the_same_time() {
    // One connection each: on a shared one the second would wait for the connection, and the
    // lock would go untested.
    let (Some(pool), Some(other)) = (pool().await, pool().await) else {
        return;
    };

    let holder = tokio::spawn(async move {
        autharie_persistence::with_tx(&other, db_error, async |tx: SharedTx<'_>| {
            PostgresDataPlaneRepository::new(&tx).nodes_in_use().await?;
            tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            Ok(())
        })
        .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let started = std::time::Instant::now();
    autharie_persistence::with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresDataPlaneRepository::new(&tx).nodes_in_use().await
    })
    .await
    .expect("the second check ran");
    let waited = started.elapsed();

    holder
        .await
        .expect("the first check finished")
        .expect("the first check ran");
    assert!(
        waited >= std::time::Duration::from_millis(300),
        "the second check did not wait for the first: {waited:?}"
    );
}
