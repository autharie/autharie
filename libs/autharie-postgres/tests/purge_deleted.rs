//! What the retention purge removes, and what it must not.
//!
//! The rule is SQL, and it deletes rows permanently -- `actions` cascade with
//! them -- so it is checked against a real Postgres rather than a mock.
//!
//! Runs only when `DATABASE_URL` is set. See `heartbeat_activates.rs`.

use autharie_domain::{
    CoreError,
    dataplane::{
        entities::DataPlane,
        ports::DataPlaneRepository,
        value_objects::{Capacity, DataPlaneAllocation, Region},
    },
    deployments::{
        Deployment, DeploymentId, DeploymentKind, DeploymentName, DeploymentStatus,
        ports::DeploymentRepository,
    },
    organisation::OrganisationId,
    user::UserId,
    version::Version,
};
use autharie_postgres::{
    dataplane::PostgresDataPlaneRepository, deployments::PostgresDeploymentRepository,
};
use chrono::{Duration, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use autharie_persistence::{SharedTx, in_scratch_tx};

mod support;
use support::pool;

const TEST_REGION: &str = "purge-deleted-test";

async fn seed(
    tx: &SharedTx<'_>,
    statuses: &[DeploymentStatus],
) -> Result<Vec<Deployment>, CoreError> {
    let dataplanes = PostgresDataPlaneRepository::new(tx);
    let deployments = PostgresDeploymentRepository::new(tx);

    // Deployments reference an organisation and a user. Neither has a
    // repository this test needs, so both are inserted directly.
    let organisation_id = OrganisationId(Uuid::new_v4());
    let user_id = UserId(Uuid::new_v4());
    {
        let mut guard = tx.lock().await;
        sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'purge', $3)")
            .bind(user_id.0)
            .bind(format!("{}@purge.test", user_id.0))
            .bind(user_id.0.to_string())
            .execute(&mut ***guard)
            .await
            .map_err(|e| CoreError::DatabaseError {
                message: e.to_string(),
            })?;

        sqlx::query(
            "INSERT INTO organisations \
             (id, name, slug, owner_id, status, plan, max_instances, max_users, \
              max_storage_gb, created_at, updated_at) \
             VALUES ($1, 'purge', $2, $3, 'active', 'free', 1, 1, 1, now(), now())",
        )
        .bind(organisation_id.0)
        .bind(organisation_id.0.to_string())
        .bind(user_id.0)
        .execute(&mut ***guard)
        .await
        .map_err(|e| CoreError::DatabaseError {
            message: e.to_string(),
        })?;
    }

    let dataplane = DataPlane::new(
        DataPlaneAllocation::Shared,
        Region::new(TEST_REGION),
        Capacity::new(8_000, 16_384, 200).expect("non-zero capacity"),
    );
    dataplanes.save(&dataplane).await?;

    let mut saved = Vec::new();
    for (index, status) in statuses.iter().enumerate() {
        let deployment = deployment(
            dataplane.id,
            organisation_id,
            user_id,
            status.clone(),
            index,
        );
        deployments.insert(deployment.clone()).await?;
        saved.push(deployment);
    }

    // Age every row past the retention window in one statement: the
    // repository has no way to write `updated_at` directly, and the
    // alternative is waiting a month.
    {
        let mut guard = tx.lock().await;
        sqlx::query("UPDATE deployments SET updated_at = $1 WHERE dataplane_id = $2")
            .bind(Utc::now() - Duration::days(90))
            .bind(dataplane.id.0)
            .execute(&mut ***guard)
            .await
            .map_err(|e| CoreError::DatabaseError {
                message: e.to_string(),
            })?;
    }

    Ok(saved)
}

async fn cleanup(pool: &PgPool) {
    sqlx::query("DELETE FROM organisations WHERE name = 'purge'")
        .execute(pool)
        .await
        .expect("cleanup");
    sqlx::query("DELETE FROM users WHERE name = 'purge'")
        .execute(pool)
        .await
        .expect("cleanup");
    sqlx::query("DELETE FROM data_planes WHERE region = $1")
        .bind(TEST_REGION)
        .execute(pool)
        .await
        .expect("cleanup");
}

fn database_error(error: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: error.to_string(),
    }
}

/// Saves one deployment per status, ages them all past the retention window,
/// purges, and reports which survived.
async fn survivors_after_purge(
    pool: &PgPool,
    statuses: &[DeploymentStatus],
) -> Vec<DeploymentStatus> {
    let statuses = statuses.to_vec();

    let result: Result<Vec<DeploymentStatus>, CoreError> =
        in_scratch_tx(pool, database_error, async |tx| {
            let deployments = PostgresDeploymentRepository::new(&tx);
            let saved = seed(&tx, &statuses).await?;

            let before = Utc::now() - Duration::days(30);
            for prefix in deployments.list_purgeable(before).await? {
                deployments.purge(prefix.deployment(), before).await?;
            }

            let mut survivors = Vec::new();
            for deployment in saved {
                if let Some(found) = deployments.get_by_id(deployment.id).await? {
                    survivors.push(found.status);
                }
            }

            Ok(survivors)
        })
        .await;

    let survivors = result.expect("the transaction committed");

    cleanup(pool).await;

    survivors
}

fn deployment(
    dataplane_id: autharie_domain::dataplane::value_objects::DataPlaneId,
    organisation_id: OrganisationId,
    created_by: UserId,
    status: DeploymentStatus,
    index: usize,
) -> Deployment {
    let at = Utc::now();

    Deployment {
        topology: Default::default(),
        id: DeploymentId(Uuid::new_v4()),
        organisation_id,
        dataplane_id,
        // Distinct per row rather than all "purge": two live deployments in
        // one organisation cannot share a hostname (#184), and this test
        // saves one per status in the same organisation.
        name: DeploymentName(format!("purge-{index}")),
        kind: DeploymentKind::Ferriskey,
        version: Version::new(26, 0, 1),
        status,
        namespace: format!("purge-test-{}", Uuid::new_v4()),
        environment: autharie_domain::deployments::environment::Environment::Development,
        offer: None,
        restored_from: None,
        resources: autharie_domain::dataplane::value_objects::DeploymentResources::DEFAULT,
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

/// A deployment still waiting for its tear-down to be confirmed is one that
/// needs attention. Purging it would erase the evidence that something is
/// stuck, which is the opposite of what a retention policy is for.
#[tokio::test]
async fn only_a_confirmed_deletion_is_purged() {
    let Some(pool) = pool().await else {
        eprintln!("skipped: DATABASE_URL is not set");
        return;
    };

    let survivors = survivors_after_purge(
        &pool,
        &[
            DeploymentStatus::Deleted,
            DeploymentStatus::Deleting,
            DeploymentStatus::Successful,
            DeploymentStatus::Failed,
            DeploymentStatus::Pending,
        ],
    )
    .await;

    assert!(
        !survivors.contains(&DeploymentStatus::Deleted),
        "a confirmed deletion past its retention is removed"
    );
    assert_eq!(
        survivors.len(),
        4,
        "everything else survives, whatever its age: {survivors:?}"
    );
}

#[tokio::test]
async fn only_a_confirmed_deletion_past_the_bound_is_listed_and_purged() {
    let Some(pool) = pool().await else {
        eprintln!("skipped: DATABASE_URL is not set");
        return;
    };

    let result: Result<_, CoreError> = in_scratch_tx(&pool, database_error, async |tx| {
        let deployments = PostgresDeploymentRepository::new(&tx);
        let saved = seed(
            &tx,
            &[
                DeploymentStatus::Deleted,
                DeploymentStatus::Deleted,
                DeploymentStatus::Successful,
            ],
        )
        .await?;
        let (old, recent, live) = (&saved[0], &saved[1], &saved[2]);
        {
            let mut guard = tx.lock().await;
            sqlx::query("UPDATE deployments SET updated_at = $1 WHERE id = $2")
                .bind(Utc::now() - Duration::days(5))
                .bind(recent.id.0)
                .execute(&mut ***guard)
                .await
                .map_err(database_error)?;
        }

        let before = Utc::now() - Duration::days(30);
        let listed = deployments.list_purgeable(before).await?;
        let of_the_old = listed
            .iter()
            .find(|prefix| prefix.deployment() == &old.id)
            .cloned();
        let listed_ids: Vec<_> = listed.iter().map(|prefix| *prefix.deployment()).collect();

        let refused_live = deployments.purge(&live.id, before).await?;
        let refused_recent = deployments.purge(&recent.id, before).await?;
        let purged_old = deployments.purge(&old.id, before).await?;
        let purged_again = deployments.purge(&old.id, before).await?;

        Ok((
            of_the_old,
            listed_ids,
            (refused_live, refused_recent, purged_old, purged_again),
            (old.clone(), recent.id, live.id),
        ))
    })
    .await;

    cleanup(&pool).await;

    let (of_the_old, listed_ids, (refused_live, refused_recent, purged_old, purged_again), ids) =
        result.expect("the transaction committed");
    let (old, recent, live) = ids;

    let of_the_old = of_the_old.expect("the old deletion is listed");
    assert_eq!(of_the_old.organisation(), &old.organisation_id);
    assert!(!listed_ids.contains(&recent));
    assert!(!listed_ids.contains(&live));
    assert!(!refused_live);
    assert!(!refused_recent);
    assert!(purged_old);
    assert!(!purged_again);
}

#[tokio::test]
async fn a_deployment_being_restored_is_purged_only_once_the_restore_has_settled() {
    let Some(pool) = pool().await else {
        eprintln!("skipped: DATABASE_URL is not set");
        return;
    };

    let result: Result<_, CoreError> = in_scratch_tx(&pool, database_error, async |tx| {
        let deployments = PostgresDeploymentRepository::new(&tx);
        let saved = seed(
            &tx,
            &[DeploymentStatus::Deleted, DeploymentStatus::InProgress],
        )
        .await?;
        let (source, restored) = (saved[0].id, saved[1].id);
        let backup = Uuid::new_v4();
        {
            let mut guard = tx.lock().await;
            sqlx::query(
                "INSERT INTO backups (id, deployment_id, organisation_id, kind, version, \
                 postgres_major, method, protection, object_key, size_bytes, started_at, \
                 finished_at) \
                 VALUES ($1, $2, $3, 'ferriskey', '26.0.1', 17, 'physical', 'store_managed', \
                 'base/source.tar', 4096, now(), now())",
            )
            .bind(backup)
            .bind(source.0)
            .bind(saved[0].organisation_id.0)
            .execute(&mut ***guard)
            .await
            .map_err(database_error)?;
            sqlx::query("UPDATE deployments SET restored_from = $1 WHERE id = $2")
                .bind(backup)
                .bind(restored.0)
                .execute(&mut ***guard)
                .await
                .map_err(database_error)?;
        }

        let before = Utc::now() - Duration::days(30);
        let listed = async || {
            deployments
                .list_purgeable(before)
                .await
                .map(|listed| listed.iter().any(|prefix| prefix.deployment() == &source))
        };
        let during = (listed().await?, deployments.purge(&source, before).await?);

        let mut settled = deployments.get_by_id(restored).await?.expect("the restore");
        settled.status = DeploymentStatus::Successful;
        deployments.update(settled).await?;
        let after = (listed().await?, deployments.purge(&source, before).await?);

        Ok((during, after))
    })
    .await;

    cleanup(&pool).await;

    assert_eq!(
        result.expect("the transaction ran"),
        ((false, false), (true, true))
    );
}
