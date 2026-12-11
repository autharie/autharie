//! Dump restores, against the real table.
//!
//! The one-in-flight rule lives in a partial unique index, so it can only be
//! proven against a database.
//!
//! Runs only when `DATABASE_URL` is set. See `heartbeat_activates.rs`.

use autharie_domain::{
    CoreError,
    backups::dumps::{DumpName, DumpRestoreRepository, DumpRestoreStatus},
    dataplane::{
        entities::DataPlane,
        ports::DataPlaneRepository,
        value_objects::{Capacity, DataPlaneAllocation, DataPlaneId, DeploymentResources, Region},
    },
    deployments::{
        Deployment, DeploymentId, DeploymentKind, DeploymentName, DeploymentStatus,
        network::NetworkAccess, ports::DeploymentRepository,
    },
    organisation::OrganisationId,
    upgrades::policy::AutoUpgradePolicy,
    user::UserId,
    version::Version,
};
use autharie_persistence::in_scratch_tx;
use autharie_postgres::{
    backups::PostgresDumpRestoreRepository, dataplane::PostgresDataPlaneRepository,
    deployments::PostgresDeploymentRepository,
};
use chrono::{Duration, TimeZone, Utc};
use uuid::Uuid;

mod support;
use support::pool;

const TEST_REGION: &str = "dump-restores-test";

macro_rules! pool_or_skip {
    () => {
        match pool().await {
            Some(pool) => pool,
            None => {
                eprintln!("skipped: DATABASE_URL is not set");
                return;
            }
        }
    };
}

fn database_error(error: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: error.to_string(),
    }
}

fn dump(name: &str) -> DumpName {
    DumpName::new(name).expect("a dump name")
}

#[tokio::test]
async fn a_request_is_the_latest_restore_of_its_deployment() {
    let pool = pool_or_skip!();

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, database_error, async |tx| {
        let deployment = seed(&tx).await?;
        let restores = PostgresDumpRestoreRepository::new(&tx);
        let at = Utc::now();

        assert_eq!(restores.latest(&deployment.id).await?, None);

        let id = Uuid::new_v4();
        let requested = restores
            .request(id, &deployment.id, &dump("20261020T023117Z"), None, at)
            .await?;

        let latest = restores.latest(&deployment.id).await?;
        Ok((requested, latest))
    })
    .await;

    let (requested, latest) = outcome.unwrap();
    assert_eq!(requested.status, DumpRestoreStatus::Requested);
    assert_eq!(requested.dump.as_str(), "20261020T023117Z");
    assert_eq!(requested.finished_at, None);
    assert_eq!(requested.reason, None);
    assert_eq!(latest, Some(requested));
}

#[tokio::test]
async fn a_second_request_while_one_is_in_flight_is_the_typed_conflict() {
    let pool = pool_or_skip!();

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, database_error, async |tx| {
        let deployment = seed(&tx).await?;
        let restores = PostgresDumpRestoreRepository::new(&tx);
        let at = Utc::now();
        let name = dump("20261020T023117Z");

        restores
            .request(Uuid::new_v4(), &deployment.id, &name, None, at)
            .await?;
        restores
            .request(Uuid::new_v4(), &deployment.id, &name, None, at)
            .await?;
        Ok(())
    })
    .await;

    assert!(matches!(
        outcome,
        Err(CoreError::DumpRestoreInFlight { .. })
    ));
}

#[tokio::test]
async fn another_deployment_is_not_blocked_by_an_in_flight_restore() {
    let pool = pool_or_skip!();

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, database_error, async |tx| {
        let first = seed(&tx).await?;
        let second = seed(&tx).await?;
        let restores = PostgresDumpRestoreRepository::new(&tx);
        let at = Utc::now();
        let name = dump("20261020T023117Z");

        restores
            .request(Uuid::new_v4(), &first.id, &name, None, at)
            .await?;
        restores
            .request(Uuid::new_v4(), &second.id, &name, None, at)
            .await?;
        Ok(())
    })
    .await;

    outcome.unwrap();
}

#[tokio::test]
async fn settling_marks_the_restore_and_frees_the_slot() {
    let pool = pool_or_skip!();

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, database_error, async |tx| {
        let deployment = seed(&tx).await?;
        let restores = PostgresDumpRestoreRepository::new(&tx);
        let at = Utc::now();
        let name = dump("20261020T023117Z");

        let first = restores
            .request(Uuid::new_v4(), &deployment.id, &name, None, at)
            .await?;
        let settled = restores
            .settle(
                first.id,
                &deployment.id,
                DumpRestoreStatus::Failed,
                Some("pg_restore refused"),
                at + Duration::minutes(3),
            )
            .await?;
        let second = restores
            .request(
                Uuid::new_v4(),
                &deployment.id,
                &name,
                None,
                at + Duration::minutes(4),
            )
            .await?;
        let latest = restores.latest(&deployment.id).await?;

        Ok((first, settled, second, latest))
    })
    .await;

    let (first, settled, second, latest) = outcome.unwrap();
    let settled = settled.expect("the restore in flight was settled");
    assert_eq!(settled.id, first.id);
    assert_eq!(settled.status, DumpRestoreStatus::Failed);
    assert_eq!(settled.reason.as_deref(), Some("pg_restore refused"));
    assert!(settled.finished_at.is_some());
    assert_eq!(latest, Some(second));
}

#[tokio::test]
async fn an_answer_to_another_restore_leaves_the_one_in_flight_alone() {
    let pool = pool_or_skip!();

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, database_error, async |tx| {
        let deployment = seed(&tx).await?;
        let elsewhere = seed(&tx).await?;
        let restores = PostgresDumpRestoreRepository::new(&tx);
        let at = Utc::now();
        let name = dump("20261020T023117Z");

        let earlier = restores
            .request(Uuid::new_v4(), &deployment.id, &name, None, at)
            .await?;
        restores
            .settle(
                earlier.id,
                &deployment.id,
                DumpRestoreStatus::Failed,
                Some("nobody answered"),
                at + Duration::hours(2),
            )
            .await?;
        let in_flight = restores
            .request(
                Uuid::new_v4(),
                &deployment.id,
                &name,
                None,
                at + Duration::hours(3),
            )
            .await?;

        let late = restores
            .settle(
                earlier.id,
                &deployment.id,
                DumpRestoreStatus::Succeeded,
                None,
                at + Duration::hours(4),
            )
            .await?;
        let misaddressed = restores
            .settle(
                in_flight.id,
                &elsewhere.id,
                DumpRestoreStatus::Succeeded,
                None,
                at + Duration::hours(4),
            )
            .await?;
        let latest = restores.latest(&deployment.id).await?;

        Ok((late, misaddressed, in_flight, latest))
    })
    .await;

    let (late, misaddressed, in_flight, latest) = outcome.unwrap();
    assert_eq!(late, None);
    assert_eq!(misaddressed, None);
    assert_eq!(latest, Some(in_flight));
}

#[tokio::test]
async fn settling_with_nothing_in_flight_changes_nothing() {
    let pool = pool_or_skip!();

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, database_error, async |tx| {
        let deployment = seed(&tx).await?;
        let restores = PostgresDumpRestoreRepository::new(&tx);
        let at = Utc::now();

        let nothing = restores
            .settle(
                Uuid::new_v4(),
                &deployment.id,
                DumpRestoreStatus::Succeeded,
                None,
                at,
            )
            .await?;

        let asked = restores
            .request(
                Uuid::new_v4(),
                &deployment.id,
                &dump("20261020T023117Z"),
                None,
                at,
            )
            .await?;
        restores
            .settle(
                asked.id,
                &deployment.id,
                DumpRestoreStatus::Succeeded,
                None,
                at,
            )
            .await?;
        let again = restores
            .settle(
                asked.id,
                &deployment.id,
                DumpRestoreStatus::Failed,
                Some("late"),
                at,
            )
            .await?;
        let latest = restores.latest(&deployment.id).await?;

        Ok((nothing, again, latest))
    })
    .await;

    let (nothing, again, latest) = outcome.unwrap();
    assert_eq!(nothing, None);
    assert_eq!(again, None);
    assert_eq!(
        latest.expect("a restore").status,
        DumpRestoreStatus::Succeeded
    );
}

#[tokio::test]
async fn only_old_requested_rows_are_failed_as_overdue() {
    let pool = pool_or_skip!();

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, database_error, async |tx| {
        let stale = seed(&tx).await?;
        let fresh = seed(&tx).await?;
        let settled = seed(&tx).await?;
        let restores = PostgresDumpRestoreRepository::new(&tx);
        let now = Utc::now();
        let name = dump("20261020T023117Z");

        restores
            .request(
                Uuid::new_v4(),
                &stale.id,
                &name,
                None,
                now - Duration::hours(3),
            )
            .await?;
        restores
            .request(
                Uuid::new_v4(),
                &fresh.id,
                &name,
                None,
                now - Duration::minutes(5),
            )
            .await?;
        let answered = restores
            .request(
                Uuid::new_v4(),
                &settled.id,
                &name,
                None,
                now - Duration::hours(4),
            )
            .await?;
        restores
            .settle(
                answered.id,
                &settled.id,
                DumpRestoreStatus::Succeeded,
                None,
                now - Duration::hours(3),
            )
            .await?;

        let failed = restores
            .fail_overdue(now - Duration::hours(2), "nobody answered")
            .await?;

        Ok((
            failed,
            restores.latest(&stale.id).await?,
            restores.latest(&fresh.id).await?,
            restores.latest(&settled.id).await?,
        ))
    })
    .await;

    let (failed, stale, fresh, settled) = outcome.unwrap();
    assert!(failed >= 1);
    let stale = stale.expect("a restore");
    assert_eq!(stale.status, DumpRestoreStatus::Failed);
    assert_eq!(stale.reason.as_deref(), Some("nobody answered"));
    assert!(stale.finished_at.is_some());
    assert_eq!(
        fresh.expect("a restore").status,
        DumpRestoreStatus::Requested
    );
    assert_eq!(
        settled.expect("a restore").status,
        DumpRestoreStatus::Succeeded
    );
}

async fn seed(tx: &autharie_persistence::SharedTx<'_>) -> Result<Deployment, CoreError> {
    let dataplanes = PostgresDataPlaneRepository::new(tx);
    let deployments = PostgresDeploymentRepository::new(tx);

    let dataplane = DataPlane::new(
        DataPlaneAllocation::Shared,
        Region::new(TEST_REGION),
        Capacity::new(8_000, 16_384, 200).expect("non-zero capacity"),
    );
    dataplanes.save(&dataplane).await?;

    let organisation_id = OrganisationId(Uuid::new_v4());
    let user_id = UserId(Uuid::new_v4());
    {
        let mut guard = tx.lock().await;
        sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'backups', $3)")
            .bind(user_id.0)
            .bind(format!("{}@backups.test", user_id.0))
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
             VALUES ($1, $2, $3, $4, 'active', 'free', 5, 5, 5, now(), now())",
        )
        .bind(organisation_id.0)
        .bind(organisation_id.0.to_string())
        .bind(organisation_id.0.to_string())
        .bind(user_id.0)
        .execute(&mut ***guard)
        .await
        .map_err(|e| CoreError::DatabaseError {
            message: e.to_string(),
        })?;
    }

    let now = Utc.with_ymd_and_hms(2026, 9, 1, 0, 0, 0).unwrap();
    let deployment = Deployment {
        topology: Default::default(),
        id: DeploymentId(Uuid::new_v4()),
        organisation_id,
        dataplane_id: DataPlaneId(dataplane.id.0),
        name: DeploymentName(format!("backups-{}", Uuid::new_v4())),
        kind: DeploymentKind::Keycloak,
        version: Version::parse("26.0.0").unwrap(),
        status: DeploymentStatus::Successful,
        namespace: format!("backups-test-{}", Uuid::new_v4()),
        environment: autharie_domain::deployments::environment::Environment::Development,
        offer: None,
        restored_from: None,
        resources: DeploymentResources::DEFAULT,
        created_by: user_id,
        created_at: now,
        updated_at: now,
        deployed_at: None,
        deleted_at: None,
        auto_upgrade: AutoUpgradePolicy::Manual,
        maintenance_window: None,
        network_access: NetworkAccess::Open,
        last_verified_restore_at: None,
        last_restore_drill_seconds: None,
        log_shipping_enabled: false,
        failure_reason: None,
        iam_settings: Default::default(),
        distribution: Default::default(),
    };
    deployments.insert(deployment.clone()).await?;

    Ok(deployment)
}
