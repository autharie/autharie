//! The organisations a shared data plane accepts, against a real Postgres: how
//! placement honours the list, what the list reports, and what removes its rows.
//!
//! Runs only when `DATABASE_URL` is set. See `heartbeat_activates.rs`.

use autharie_domain::{
    CoreError,
    dataplane::{
        access::{AllowedOrganisations, DataPlaneAccessRepository},
        entities::DataPlane,
        ports::DataPlaneRepository,
        value_objects::{
            Capacity, DataPlaneAllocation, DataPlaneId, DataPlaneMode, DataPlaneStatus,
            DeploymentResources, PlacementPolicy, PlacementRequest, Region,
        },
    },
    deployments::{
        Deployment, DeploymentId, DeploymentKind, DeploymentName, DeploymentStatus,
        ports::DeploymentRepository,
    },
    organisation::OrganisationId,
    user::UserId,
};
use autharie_persistence::{SharedTx, in_scratch_tx};
use autharie_postgres::{
    dataplane::{PostgresDataPlaneAccessRepository, PostgresDataPlaneRepository},
    deployments::PostgresDeploymentRepository,
};
use chrono::{Duration, Utc};
use uuid::Uuid;

mod support;
use support::pool;

type Hosted = Vec<(OrganisationId, u32)>;

const REGION: &str = "dataplane-access-test";

fn failed(error: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: error.to_string(),
    }
}

async fn plane(dataplanes: &PostgresDataPlaneRepository<'_>) -> Result<DataPlane, CoreError> {
    let capacity = Capacity::new(64_000, 131_072, 2_000)?;
    let mut plane = DataPlane::new(DataPlaneAllocation::Shared, Region::new(REGION), capacity);
    plane.status = DataPlaneStatus::Active;
    dataplanes.save(&plane).await?;
    dataplanes
        .touch_last_seen(&plane.id, Utc::now(), None, None)
        .await?;

    Ok(plane)
}

async fn organisation(tx: &SharedTx<'_>) -> Result<(UserId, OrganisationId), CoreError> {
    let user = UserId(Uuid::new_v4());
    let organisation = OrganisationId(Uuid::new_v4());
    let mut guard = tx.lock().await;

    sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'access', $3)")
        .bind(user.0)
        .bind(format!("{}@access.test", user.0))
        .bind(user.0.to_string())
        .execute(&mut ***guard)
        .await
        .map_err(failed)?;
    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, \
          max_storage_gb, created_at, updated_at) \
         VALUES ($1, 'access', $2, $3, 'active', 'free', 100, 1, 1, now(), now())",
    )
    .bind(organisation.0)
    .bind(organisation.0.to_string())
    .bind(user.0)
    .execute(&mut ***guard)
    .await
    .map_err(failed)?;

    Ok((user, organisation))
}

fn request(organisation: OrganisationId) -> PlacementRequest {
    PlacementRequest {
        region: None,
        organisation_id: organisation,
        mode: DataPlaneMode::Shared,
        resources: DeploymentResources::DEFAULT,
        blueprint: None,
        provider: None,
        policy: PlacementPolicy::default(),
        seen_since: Utc::now() - Duration::seconds(90),
    }
}

async fn only(tx: &SharedTx<'_>, kept: &[DataPlaneId]) -> Result<(), CoreError> {
    let kept: Vec<Uuid> = kept.iter().map(|id| id.0).collect();
    let mut guard = tx.lock().await;
    sqlx::query(
        "UPDATE data_planes SET status = CASE WHEN id = ANY($1) THEN 'active' ELSE 'draining' END",
    )
    .bind(&kept)
    .execute(&mut ***guard)
    .await
    .map_err(failed)?;

    Ok(())
}

fn allowed(ids: &[OrganisationId]) -> AllowedOrganisations {
    AllowedOrganisations::new(ids.to_vec()).expect("a list")
}

fn hosted(plane: DataPlaneId, organisation: OrganisationId, created_by: UserId) -> Deployment {
    let at = Utc::now();
    let id = DeploymentId(Uuid::new_v4());

    Deployment {
        topology: Default::default(),
        id,
        organisation_id: organisation,
        dataplane_id: plane,
        name: DeploymentName(format!("d{}", id.0.simple())),
        kind: DeploymentKind::Ferriskey,
        version: autharie_domain::version::Version::new(26, 0, 1),
        status: DeploymentStatus::Successful,
        namespace: format!("dataplane-access-{}", id.0),
        environment: autharie_domain::deployments::environment::Environment::Development,
        offer: None,
        restored_from: None,
        resources: DeploymentResources::DEFAULT,
        created_by,
        created_at: at,
        updated_at: at,
        deployed_at: None,
        deleted_at: None,
        auto_upgrade: Default::default(),
        maintenance_window: None,
        network_access: autharie_domain::deployments::network::NetworkAccess::Open,
        last_verified_restore_at: None,
        last_restore_drill_seconds: None,
        log_shipping_enabled: false,
        failure_reason: None,
        iam_settings: Default::default(),
        distribution: Default::default(),
    }
}

/// @spec-access-1
#[tokio::test]
async fn an_open_plane_accepts_any_organisation() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<Option<DataPlaneId>, CoreError> = in_scratch_tx(&pool, failed, async |tx| {
        let dataplanes = PostgresDataPlaneRepository::new(&tx);
        let (_, organisation) = organisation(&tx).await?;
        let open = plane(&dataplanes).await?;
        only(&tx, &[open.id]).await?;

        Ok(dataplanes
            .find_available(request(organisation))
            .await?
            .map(|plane| plane.id)
            .filter(|id| *id == open.id))
    })
    .await;

    assert!(result.expect("the transaction").is_some());
}

/// @spec-access-2
#[tokio::test]
async fn a_restricted_plane_is_never_chosen_for_an_organisation_it_does_not_list() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<(bool, bool, bool), CoreError> = in_scratch_tx(&pool, failed, async |tx| {
        let dataplanes = PostgresDataPlaneRepository::new(&tx);
        let access = PostgresDataPlaneAccessRepository::new(&tx);
        let (_, a) = organisation(&tx).await?;
        let (_, b) = organisation(&tx).await?;
        let (_, c) = organisation(&tx).await?;
        let restricted = plane(&dataplanes).await?;
        let open = plane(&dataplanes).await?;
        access.replace(&restricted.id, &allowed(&[a, b])).await?;

        only(&tx, &[restricted.id]).await?;
        let a_on_restricted = dataplanes
            .find_available(request(a))
            .await?
            .is_some_and(|plane| plane.id == restricted.id);

        only(&tx, &[restricted.id, open.id]).await?;
        let mut c_always_on_open = true;
        for _ in 0..4 {
            c_always_on_open &= dataplanes
                .find_available(request(c))
                .await?
                .is_some_and(|plane| plane.id == open.id);
        }

        only(&tx, &[restricted.id]).await?;
        let c_alone_on_restricted = dataplanes.find_available(request(c)).await?.is_none();

        Ok((a_on_restricted, c_always_on_open, c_alone_on_restricted))
    })
    .await;

    let (a_on_restricted, c_always_on_open, c_alone_on_restricted) =
        result.expect("the transaction");
    assert!(a_on_restricted, "a listed organisation is placed on it");
    assert!(c_always_on_open, "the others go to the open plane");
    assert!(c_alone_on_restricted, "and never to the restricted one");
}

#[tokio::test]
async fn the_region_statement_honours_the_list_too() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<(bool, bool), CoreError> = in_scratch_tx(&pool, failed, async |tx| {
        let dataplanes = PostgresDataPlaneRepository::new(&tx);
        let access = PostgresDataPlaneAccessRepository::new(&tx);
        let (_, a) = organisation(&tx).await?;
        let (_, c) = organisation(&tx).await?;
        let region = Region::new(format!("dataplane-access-region-{}", Uuid::new_v4()));
        let capacity = Capacity::new(64_000, 131_072, 2_000)?;
        let mut only = DataPlane::new(DataPlaneAllocation::Shared, region.clone(), capacity);
        only.status = DataPlaneStatus::Active;
        dataplanes.save(&only).await?;
        dataplanes
            .touch_last_seen(&only.id, Utc::now(), None, None)
            .await?;
        access.replace(&only.id, &allowed(&[a])).await?;

        let regional = |organisation| PlacementRequest {
            region: Some(region.clone()),
            ..request(organisation)
        };

        Ok((
            dataplanes.find_available(regional(a)).await?.is_some(),
            dataplanes.find_available(regional(c)).await?.is_none(),
        ))
    })
    .await;

    assert_eq!(result.expect("the transaction"), (true, true));
}

/// @spec-access-8
#[tokio::test]
async fn an_organisation_taken_off_the_list_stays_hosted_and_is_not_placed_again() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<(Hosted, i64, bool, bool), CoreError> =
        in_scratch_tx(&pool, failed, async |tx| {
            let dataplanes = PostgresDataPlaneRepository::new(&tx);
            let deployments = PostgresDeploymentRepository::new(&tx);
            let access = PostgresDataPlaneAccessRepository::new(&tx);
            let (user_a, a) = organisation(&tx).await?;
            let (user_c, c) = organisation(&tx).await?;
            let restricted = plane(&dataplanes).await?;
            access.replace(&restricted.id, &allowed(&[a, c])).await?;
            deployments.insert(hosted(restricted.id, c, user_c)).await?;
            deployments.insert(hosted(restricted.id, c, user_c)).await?;
            deployments.insert(hosted(restricted.id, a, user_a)).await?;

            access.replace(&restricted.id, &allowed(&[a])).await?;

            let outside = access.hosted_outside(&restricted.id).await?;
            let still_there = dataplanes.current_load(&restricted.id).await?;
            only(&tx, &[restricted.id]).await?;
            let c_refused = dataplanes.find_available(request(c)).await?.is_none();
            let a_accepted = dataplanes.find_available(request(a)).await?.is_some();

            Ok((outside, i64::from(still_there), c_refused, a_accepted))
        })
        .await;

    let (outside, still_there, c_refused, a_accepted) = result.expect("the transaction");
    assert_eq!(outside.len(), 1);
    assert_eq!(outside[0].1, 2);
    assert_eq!(still_there, 3, "nothing was moved or deleted");
    assert!(c_refused);
    assert!(a_accepted);
}

#[tokio::test]
async fn a_deleted_deployment_and_an_open_plane_host_nobody_outside() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<(usize, usize), CoreError> = in_scratch_tx(&pool, failed, async |tx| {
        let dataplanes = PostgresDataPlaneRepository::new(&tx);
        let deployments = PostgresDeploymentRepository::new(&tx);
        let access = PostgresDataPlaneAccessRepository::new(&tx);
        let (user_a, a) = organisation(&tx).await?;
        let (user_c, c) = organisation(&tx).await?;
        let plane = plane(&dataplanes).await?;
        deployments.insert(hosted(plane.id, c, user_c)).await?;
        let open = access.hosted_outside(&plane.id).await?.len();

        access.replace(&plane.id, &allowed(&[a])).await?;
        let mut gone = hosted(plane.id, c, user_c);
        gone.deleted_at = Some(Utc::now());
        deployments.insert(gone).await?;
        deployments.insert(hosted(plane.id, a, user_a)).await?;
        let deleted_one_is_not_counted = access
            .hosted_outside(&plane.id)
            .await?
            .iter()
            .map(|(_, count)| *count as usize)
            .sum();

        Ok((open, deleted_one_is_not_counted))
    })
    .await;

    assert_eq!(result.expect("the transaction"), (0, 1));
}

#[tokio::test]
async fn replacing_the_list_stores_exactly_the_new_one() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<(usize, usize, usize), CoreError> =
        in_scratch_tx(&pool, failed, async |tx| {
            let dataplanes = PostgresDataPlaneRepository::new(&tx);
            let access = PostgresDataPlaneAccessRepository::new(&tx);
            let (_, a) = organisation(&tx).await?;
            let (_, b) = organisation(&tx).await?;
            let plane = plane(&dataplanes).await?;

            access.replace(&plane.id, &allowed(&[a, b])).await?;
            let two = access.allowed(&plane.id).await?.len();
            access.replace(&plane.id, &allowed(&[b])).await?;
            let one = access.allowed(&plane.id).await?.len();
            access.replace(&plane.id, &allowed(&[])).await?;
            let none = access.allowed(&plane.id).await?.len();

            Ok((two, one, none))
        })
        .await;

    assert_eq!(result.expect("the transaction"), (2, 1, 0));
}

#[tokio::test]
async fn an_organisation_is_admitted_when_one_plane_of_the_scope_is_open_or_lists_it() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<[bool; 5], CoreError> = in_scratch_tx(&pool, failed, async |tx| {
        let dataplanes = PostgresDataPlaneRepository::new(&tx);
        let access = PostgresDataPlaneAccessRepository::new(&tx);
        let (_, a) = organisation(&tx).await?;
        let (_, c) = organisation(&tx).await?;
        let restricted = plane(&dataplanes).await?;
        let open = plane(&dataplanes).await?;
        access.replace(&restricted.id, &allowed(&[a])).await?;

        let mut full = plane(&dataplanes).await?;
        full.status = DataPlaneStatus::Disabled;
        dataplanes.save(&full).await?;

        let region = Region::new(format!("dataplane-access-scope-{}", Uuid::new_v4()));
        let mut regional = DataPlane::new(
            DataPlaneAllocation::Shared,
            region.clone(),
            Capacity::new(1, 1, 1)?,
        );
        regional.status = DataPlaneStatus::Disabled;
        dataplanes.save(&regional).await?;
        access.replace(&regional.id, &allowed(&[a])).await?;

        Ok([
            access.admits_any(&c, &[restricted.id], None).await?,
            access.admits_any(&a, &[restricted.id], None).await?,
            access
                .admits_any(&c, &[restricted.id, open.id], None)
                .await?,
            access.admits_any(&c, &[], Some(&region)).await?,
            access.admits_any(&a, &[], Some(&region)).await?,
        ])
    })
    .await;

    assert_eq!(
        result.expect("the transaction"),
        [false, true, true, false, true],
        "the status of a plane does not matter, only its list"
    );
}

/// @spec-access-13
#[tokio::test]
async fn removing_a_plane_or_an_organisation_removes_its_rows() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<(i64, i64, i64), CoreError> = in_scratch_tx(&pool, failed, async |tx| {
        let dataplanes = PostgresDataPlaneRepository::new(&tx);
        let access = PostgresDataPlaneAccessRepository::new(&tx);
        let (_, a) = organisation(&tx).await?;
        let (_, b) = organisation(&tx).await?;
        let kept = plane(&dataplanes).await?;
        let removed = plane(&dataplanes).await?;
        access.replace(&kept.id, &allowed(&[a, b])).await?;
        access.replace(&removed.id, &allowed(&[a])).await?;

        let count = |plane: DataPlaneId| {
            let tx = tx.clone();
            async move {
                let mut guard = tx.lock().await;
                sqlx::query_scalar::<_, i64>(
                    "SELECT count(*) FROM data_plane_organisations WHERE data_plane_id = $1",
                )
                .bind(plane.0)
                .fetch_one(&mut ***guard)
                .await
                .map_err(failed)
            }
        };

        {
            let mut guard = tx.lock().await;
            sqlx::query("DELETE FROM data_planes WHERE id = $1")
                .bind(removed.id.0)
                .execute(&mut ***guard)
                .await
                .map_err(failed)?;
        }
        let after_plane = count(removed.id).await?;

        {
            let mut guard = tx.lock().await;
            sqlx::query("DELETE FROM organisations WHERE id = $1")
                .bind(a.0)
                .execute(&mut ***guard)
                .await
                .map_err(failed)?;
        }
        let after_organisation = count(kept.id).await?;
        let for_the_deleted: i64 = {
            let mut guard = tx.lock().await;
            sqlx::query_scalar(
                "SELECT count(*) FROM data_plane_organisations WHERE organisation_id = $1",
            )
            .bind(a.0)
            .fetch_one(&mut ***guard)
            .await
            .map_err(failed)?
        };

        Ok((after_plane, after_organisation, for_the_deleted))
    })
    .await;

    assert_eq!(
        result.expect("the transaction"),
        (0, 1, 0),
        "the plane's rows and the deleted organisation's rows are gone, the other one stays"
    );
}

/// @spec-access-15
#[tokio::test]
async fn a_soft_deleted_organisation_leaves_the_lists_and_an_emptied_plane_opens_again() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<(i64, i64, bool, bool), CoreError> =
        in_scratch_tx(&pool, failed, async |tx| {
            let dataplanes = PostgresDataPlaneRepository::new(&tx);
            let access = PostgresDataPlaneAccessRepository::new(&tx);
            let (_, a) = organisation(&tx).await?;
            let (_, b) = organisation(&tx).await?;
            let (_, c) = organisation(&tx).await?;
            let only_a = plane(&dataplanes).await?;
            let a_and_b = plane(&dataplanes).await?;
            access.replace(&only_a.id, &allowed(&[a])).await?;
            access.replace(&a_and_b.id, &allowed(&[a, b])).await?;

            {
                let mut guard = tx.lock().await;
                sqlx::query(
                    "UPDATE organisations SET status = 'deleted', deleted_at = now() WHERE id = $1",
                )
                .bind(a.0)
                .execute(&mut ***guard)
                .await
                .map_err(failed)?;
            }

            let rows = |plane: DataPlaneId| {
                let tx = tx.clone();
                async move {
                    let mut guard = tx.lock().await;
                    sqlx::query_scalar::<_, i64>(
                        "SELECT count(*) FROM data_plane_organisations WHERE data_plane_id = $1",
                    )
                    .bind(plane.0)
                    .fetch_one(&mut ***guard)
                    .await
                    .map_err(failed)
                }
            };
            let left_on_only_a = rows(only_a.id).await?;
            let left_on_a_and_b = rows(a_and_b.id).await?;

            only(&tx, &[only_a.id]).await?;
            let c_placed_on_emptied = dataplanes
                .find_available(request(c))
                .await?
                .is_some_and(|plane| plane.id == only_a.id);

            only(&tx, &[a_and_b.id]).await?;
            let c_refused_on_b = dataplanes.find_available(request(c)).await?.is_none();

            Ok((
                left_on_only_a,
                left_on_a_and_b,
                c_placed_on_emptied,
                c_refused_on_b,
            ))
        })
        .await;

    assert_eq!(
        result.expect("the transaction"),
        (0, 1, true, true),
        "the deleted organisation leaves both lists, the emptied plane is open, B's plane stays restricted"
    );
}
