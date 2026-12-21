//! Instance health against a real Postgres: the data plane filter, the upsert
//! and the cascade are all in its SQL.
//!
//! Runs only when `DATABASE_URL` is set. See `heartbeat_activates.rs`.

use autharie_domain::{
    CoreError,
    dataplane::{
        entities::DataPlane,
        ports::DataPlaneRepository,
        value_objects::{Capacity, DataPlaneAllocation, DataPlaneId, DeploymentResources, Region},
    },
    deployments::{
        Deployment, DeploymentId, DeploymentKind, DeploymentName, DeploymentStatus,
        instance_health::{InstanceHealthReport, InstanceHealthRepository},
        ports::DeploymentRepository,
    },
    organisation::OrganisationId,
    user::UserId,
    version::Version,
};
use autharie_persistence::{SharedTx, in_scratch_tx};
use autharie_postgres::{
    dataplane::PostgresDataPlaneRepository,
    deployments::{PostgresDeploymentRepository, PostgresInstanceHealthRepository},
};
use chrono::{Duration, SubsecRound, Utc};
use sqlx::PgPool;
use uuid::Uuid;

mod support;
use support::pool;

fn db_error(error: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: error.to_string(),
    }
}

async fn data_plane(tx: &SharedTx<'_>) -> DataPlane {
    let dataplane = DataPlane::new(
        DataPlaneAllocation::Shared,
        Region::new("dataplane-actions"),
        Capacity::new(8_000, 16_384, 200).expect("non-zero capacity"),
    );
    PostgresDataPlaneRepository::new(tx)
        .save(&dataplane)
        .await
        .expect("the data plane is saved");
    dataplane
}

async fn a_deployment(tx: &SharedTx<'_>, dataplane_id: DataPlaneId) -> Deployment {
    let organisation_id = OrganisationId(Uuid::new_v4());
    let user_id = UserId(Uuid::new_v4());
    {
        let mut guard = tx.lock().await;
        sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, $3, $4)")
            .bind(user_id.0)
            .bind(format!("{}@instance-health.test", user_id.0))
            .bind("instance-health")
            .bind(user_id.0.to_string())
            .execute(&mut ***guard)
            .await
            .expect("the user is saved");

        sqlx::query(
            "INSERT INTO organisations \
             (id, name, slug, owner_id, status, plan, max_instances, max_users, \
              max_storage_gb, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, 'active', 'free', 1, 1, 1, now(), now())",
        )
        .bind(organisation_id.0)
        .bind("instance-health")
        .bind(organisation_id.0.to_string())
        .bind(user_id.0)
        .execute(&mut ***guard)
        .await
        .expect("the organisation is saved");
    }

    let deployment = deployment(dataplane_id, organisation_id, user_id);
    PostgresDeploymentRepository::new(tx)
        .insert(deployment.clone())
        .await
        .expect("the deployment is saved");
    deployment
}

fn deployment(
    dataplane_id: DataPlaneId,
    organisation_id: OrganisationId,
    created_by: UserId,
) -> Deployment {
    let at = Utc::now();

    Deployment {
        topology: Default::default(),
        id: DeploymentId(Uuid::new_v4()),
        organisation_id,
        dataplane_id,
        name: DeploymentName(format!("instance-health-{}", Uuid::new_v4())),
        kind: DeploymentKind::Ferriskey,
        version: Version::new(26, 0, 1),
        status: DeploymentStatus::InProgress,
        namespace: format!("instance-health-test-{}", Uuid::new_v4()),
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

async fn scratch<T>(
    pool: &PgPool,
    work: impl AsyncFnOnce(SharedTx<'_>) -> Result<T, CoreError>,
) -> T {
    in_scratch_tx(pool, db_error, work)
        .await
        .expect("the transaction ran")
}

fn report(deployment_id: DeploymentId, ready: bool) -> InstanceHealthReport {
    InstanceHealthReport {
        deployment_id,
        ready,
        wal_archiving: None,
    }
}

#[tokio::test]
async fn a_deployment_reported_twice_in_one_batch_keeps_its_last_entry() {
    let Some(pool) = pool().await else {
        return;
    };

    scratch(&pool, async |tx| {
        let dataplane = data_plane(&tx).await;
        let mine = a_deployment(&tx, dataplane.id).await.id;
        let repository = PostgresInstanceHealthRepository::new(&tx);

        assert_eq!(
            repository
                .record_for_dataplane(
                    dataplane.id,
                    &[report(mine, true), report(mine, false)],
                    Utc::now().trunc_subsecs(6),
                )
                .await?,
            1
        );

        let row = repository
            .list_all()
            .await?
            .into_iter()
            .find(|row| row.deployment_id == mine)
            .expect("the deployment has a row");
        assert!(!row.ready);
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn an_upsert_replaces_the_previous_row_of_the_deployment() {
    let Some(pool) = pool().await else {
        return;
    };

    scratch(&pool, async |tx| {
        let dataplane = data_plane(&tx).await;
        let mine = a_deployment(&tx, dataplane.id).await.id;
        let repository = PostgresInstanceHealthRepository::new(&tx);
        let first = Utc::now().trunc_subsecs(6) - Duration::minutes(5);
        let second = first + Duration::minutes(1);

        assert_eq!(
            repository
                .record_for_dataplane(dataplane.id, &[report(mine, true)], first)
                .await?,
            1
        );
        assert_eq!(
            repository
                .record_for_dataplane(dataplane.id, &[report(mine, false)], second)
                .await?,
            1
        );

        let rows: Vec<_> = repository
            .list_all()
            .await?
            .into_iter()
            .filter(|row| row.deployment_id == mine)
            .collect();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].ready);
        assert_eq!(rows[0].reported_at, second);
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn a_deployment_on_another_data_plane_is_not_written() {
    let Some(pool) = pool().await else {
        return;
    };

    scratch(&pool, async |tx| {
        let reporting = data_plane(&tx).await;
        let other = data_plane(&tx).await;
        let mine = a_deployment(&tx, reporting.id).await.id;
        let foreign = a_deployment(&tx, other.id).await.id;
        let unknown = DeploymentId(Uuid::new_v4());
        let repository = PostgresInstanceHealthRepository::new(&tx);

        let recorded = repository
            .record_for_dataplane(
                reporting.id,
                &[
                    report(mine, true),
                    report(foreign, true),
                    report(unknown, true),
                ],
                Utc::now(),
            )
            .await?;

        assert_eq!(recorded, 1);
        let written: Vec<_> = repository
            .list_all()
            .await?
            .into_iter()
            .map(|row| row.deployment_id)
            .filter(|id| [mine, foreign, unknown].contains(id))
            .collect();
        assert_eq!(written, vec![mine]);
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn deleting_a_deployment_deletes_its_instance_health() {
    let Some(pool) = pool().await else {
        return;
    };

    scratch(&pool, async |tx| {
        let dataplane = data_plane(&tx).await;
        let mine = a_deployment(&tx, dataplane.id).await.id;
        let repository = PostgresInstanceHealthRepository::new(&tx);
        repository
            .record_for_dataplane(dataplane.id, &[report(mine, true)], Utc::now())
            .await?;

        {
            let mut guard = tx.lock().await;
            sqlx::query("DELETE FROM deployments WHERE id = $1")
                .bind(mine.0)
                .execute(&mut ***guard)
                .await
                .map_err(db_error)?;
        }

        assert!(
            repository
                .list_all()
                .await?
                .iter()
                .all(|row| row.deployment_id != mine)
        );
        Ok(())
    })
    .await;
}
