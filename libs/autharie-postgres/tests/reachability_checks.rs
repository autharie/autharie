//! `get_checks_since` against a real Postgres: the window bound, the order
//! and the deployment filter are all in its SQL.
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
        ports::DeploymentRepository,
        reachability_history::{DailyCheckCount, ReachabilityCheck, ReachabilityCheckRepository},
    },
    organisation::OrganisationId,
    user::UserId,
    version::Version,
};
use autharie_persistence::{SharedTx, in_scratch_tx};
use autharie_postgres::{
    dataplane::PostgresDataPlaneRepository,
    deployments::{PostgresDeploymentRepository, PostgresReachabilityChecksRepository},
};
use chrono::{DateTime, Duration, SubsecRound, Utc};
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
            .bind(format!("{}@reachability-checks.test", user_id.0))
            .bind("reachability-checks")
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
        .bind("reachability-checks")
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
        name: DeploymentName(format!("reachability-checks-{}", Uuid::new_v4())),
        kind: DeploymentKind::Ferriskey,
        version: Version::new(26, 0, 1),
        status: DeploymentStatus::InProgress,
        namespace: format!("reachability-checks-test-{}", Uuid::new_v4()),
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

fn check(deployment_id: DeploymentId, at: DateTime<Utc>, reachable: bool) -> ReachabilityCheck {
    ReachabilityCheck {
        deployment_id,
        checked_at: at,
        reachable,
    }
}

#[tokio::test]
async fn checks_since_are_bounded_ordered_and_scoped_to_the_deployment() {
    let Some(pool) = pool().await else {
        return;
    };

    scratch(&pool, async |tx| {
        let dataplane = data_plane(&tx).await;
        let mine = a_deployment(&tx, dataplane.id).await.id;
        let other = a_deployment(&tx, dataplane.id).await.id;
        let repository = PostgresReachabilityChecksRepository::new(&tx);

        let since = Utc::now().trunc_subsecs(6) - Duration::hours(1);
        let at = |minutes: i64| since + Duration::minutes(minutes);

        let inserted = [
            check(mine, at(30), true),
            check(mine, at(-1), false),
            check(mine, at(10), false),
            check(mine, at(0), true),
            check(mine, at(10), true),
            check(other, at(5), false),
        ];
        for check in inserted {
            repository.record_check(check).await?;
        }

        let checks = repository.get_checks_since(mine, since).await?;

        assert_eq!(
            checks,
            vec![
                check(mine, at(0), true),
                check(mine, at(10), false),
                check(mine, at(10), true),
                check(mine, at(30), true),
            ]
        );
        assert!(repository.get_checks_since(mine, at(31)).await?.is_empty());
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn daily_counts_group_by_utc_day_and_leave_out_empty_days() {
    let Some(pool) = pool().await else {
        return;
    };

    scratch(&pool, async |tx| {
        let dataplane = data_plane(&tx).await;
        let mine = a_deployment(&tx, dataplane.id).await.id;
        let other = a_deployment(&tx, dataplane.id).await.id;
        let repository = PostgresReachabilityChecksRepository::new(&tx);

        let first = chrono::NaiveDate::from_ymd_opt(2026, 3, 10).unwrap();
        let at = |day: u32, hour: u32, minute: u32| {
            chrono::NaiveDate::from_ymd_opt(2026, 3, day)
                .unwrap()
                .and_hms_opt(hour, minute, 0)
                .unwrap()
                .and_utc()
        };

        let inserted = [
            check(mine, at(9, 23, 59), false),
            check(mine, at(10, 0, 0), true),
            check(mine, at(10, 8, 0), false),
            check(mine, at(10, 8, 4), false),
            check(mine, at(10, 8, 5), true),
            check(mine, at(10, 23, 59), false),
            check(mine, at(10, 12, 0), false),
            check(mine, at(12, 0, 0), true),
            check(mine, at(12, 9, 0), false),
            check(other, at(10, 5, 0), false),
        ];
        for check in inserted {
            repository.record_check(check).await?;
        }

        let counts = repository
            .daily_check_counts(
                mine,
                first.and_time(chrono::NaiveTime::MIN).and_utc(),
                at(12, 9, 2),
            )
            .await?;

        assert_eq!(
            counts,
            vec![
                DailyCheckCount {
                    day: first,
                    checks: 6,
                    failed: 4,
                    down_seconds: 5 * 60,
                },
                DailyCheckCount {
                    day: first + Duration::days(2),
                    checks: 2,
                    failed: 1,
                    down_seconds: 2 * 60,
                },
            ]
        );
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn first_checks_are_the_earliest_check_and_the_earliest_answer() {
    let Some(pool) = pool().await else {
        return;
    };

    scratch(&pool, async |tx| {
        let dataplane = data_plane(&tx).await;
        let mine = a_deployment(&tx, dataplane.id).await.id;
        let other = a_deployment(&tx, dataplane.id).await.id;
        let repository = PostgresReachabilityChecksRepository::new(&tx);
        let at = |minute: i64| DateTime::from_timestamp(1_800_000_000 + 60 * minute, 0).unwrap();

        let none = repository.first_checks(mine).await?;
        assert_eq!(none.first_checked_at, None);
        assert_eq!(none.first_reachable_at, None);

        for (minute, reachable) in [(2, true), (0, false), (1, false), (3, true)] {
            repository
                .record_check(check(mine, at(minute), reachable))
                .await?;
        }
        repository.record_check(check(other, at(-10), true)).await?;

        let first = repository.first_checks(mine).await?;
        assert_eq!(first.first_checked_at, Some(at(0)));
        assert_eq!(first.first_reachable_at, Some(at(2)));

        let failing = repository.first_checks(other).await?;
        assert_eq!(failing.first_reachable_at, Some(at(-10)));
        Ok(())
    })
    .await;
}

async fn unreachable(
    repository: &PostgresReachabilityChecksRepository<'_>,
    ids: &[DeploymentId],
    observed_after: DateTime<Utc>,
) -> std::collections::HashMap<DeploymentId, DateTime<Utc>> {
    repository
        .unreachable_since(ids, observed_after)
        .await
        .expect("the query ran")
}

#[tokio::test]
async fn unreachable_since_is_the_first_check_of_the_trailing_failed_run() {
    let Some(pool) = pool().await else {
        return;
    };

    scratch(&pool, async |tx| {
        let dataplane = data_plane(&tx).await;
        let after_ok = a_deployment(&tx, dataplane.id).await.id;
        let around_ok = a_deployment(&tx, dataplane.id).await.id;
        let repository = PostgresReachabilityChecksRepository::new(&tx);

        let now = Utc::now().trunc_subsecs(6);
        let at = |seconds: i64| now - Duration::seconds(seconds);

        for c in [
            check(after_ok, at(180), true),
            check(after_ok, at(120), false),
            check(after_ok, at(60), false),
            check(around_ok, at(180), false),
            check(around_ok, at(120), true),
            check(around_ok, at(60), false),
        ] {
            repository.record_check(c).await?;
        }

        let found = unreachable(&repository, &[after_ok, around_ok], at(300)).await;

        assert_eq!(found.get(&after_ok), Some(&at(120)));
        assert_eq!(found.get(&around_ok), Some(&at(60)));
        Ok(())
    })
    .await;
}

#[tokio::test]
async fn unreachable_since_leaves_out_what_is_reachable_unchecked_or_stale() {
    let Some(pool) = pool().await else {
        return;
    };

    scratch(&pool, async |tx| {
        let dataplane = data_plane(&tx).await;
        let latest_ok = a_deployment(&tx, dataplane.id).await.id;
        let unchecked = a_deployment(&tx, dataplane.id).await.id;
        let stale = a_deployment(&tx, dataplane.id).await.id;
        let down = a_deployment(&tx, dataplane.id).await.id;
        let repository = PostgresReachabilityChecksRepository::new(&tx);

        let now = Utc::now().trunc_subsecs(6);
        let at = |seconds: i64| now - Duration::seconds(seconds);

        for c in [
            check(latest_ok, at(120), false),
            check(latest_ok, at(60), true),
            check(stale, at(400), false),
            check(down, at(30), false),
        ] {
            repository.record_check(c).await?;
        }

        let ids = [latest_ok, unchecked, stale, down];
        let found = unreachable(&repository, &ids, at(300)).await;

        assert_eq!(found.len(), 1);
        assert_eq!(found.get(&down), Some(&at(30)));
        assert!(unreachable(&repository, &[], at(300)).await.is_empty());
        Ok(())
    })
    .await;
}
