use autharie_domain::{
    CoreError,
    activity::{ActivityWindow, BucketValue, MetricKey, ports::ActivityRepository},
};
use autharie_persistence::{SharedTx, in_scratch_tx};
use autharie_postgres::activity::PostgresActivityRepository;
use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

mod support;
use support::pool;

fn map_err(e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: e.to_string(),
    }
}

fn at(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .expect("a valid instant")
        .with_timezone(&Utc)
}

fn from() -> DateTime<Utc> {
    at("2001-03-01T00:00:00Z")
}

fn window() -> ActivityWindow {
    ActivityWindow::try_new(from(), from() + Duration::hours(3), 3600).expect("a valid window")
}

fn values(rows: Vec<BucketValue>) -> Vec<(i64, i64)> {
    let mut rows: Vec<_> = rows.into_iter().map(|row| (row.index, row.value)).collect();
    rows.sort();
    rows
}

struct Seed {
    organisation: Uuid,
    user: Uuid,
    dataplane: Uuid,
}

async fn seed(tx: &SharedTx<'_>) -> Result<Seed, CoreError> {
    let seed = Seed {
        organisation: Uuid::new_v4(),
        user: Uuid::new_v4(),
        dataplane: Uuid::new_v4(),
    };
    let mut guard = tx.lock().await;

    sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'activity', $3)")
        .bind(seed.user)
        .bind(format!("{}@activity.test", seed.user))
        .bind(seed.user.to_string())
        .execute(&mut ***guard)
        .await
        .map_err(map_err)?;

    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, \
          max_storage_gb, created_at, updated_at) \
         VALUES ($1, 'activity', $2, $3, 'active', 'free', 5, 5, 5, now(), now())",
    )
    .bind(seed.organisation)
    .bind(seed.organisation.to_string())
    .bind(seed.user)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;

    sqlx::query(
        "INSERT INTO data_planes \
         (id, mode, region, status, capacity_cpu_millis, capacity_memory_mib, \
          capacity_storage_gib, created_at, updated_at) \
         VALUES ($1, 'shared', 'activity', 'active', 8000, 16384, 200, now(), now())",
    )
    .bind(seed.dataplane)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;

    Ok(seed)
}

async fn a_deployment(
    tx: &SharedTx<'_>,
    seed: &Seed,
    created_at: DateTime<Utc>,
) -> Result<Uuid, CoreError> {
    let id = Uuid::new_v4();
    let name = format!("a{}", &id.simple().to_string()[..12]);
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO deployments \
         (id, organisation_id, dataplane_id, name, kind, status, namespace, version, \
          cpu_millis, memory_mib, storage_gib, created_by, created_at, updated_at, hostname_slug) \
         VALUES ($1, $2, $3, $4, 'ferriskey', 'successful', $5, '26.0.0', \
                 500, 1024, 1, $6, $7, $7, $4)",
    )
    .bind(id)
    .bind(seed.organisation)
    .bind(seed.dataplane)
    .bind(&name)
    .bind(format!("activity-{name}"))
    .bind(seed.user)
    .bind(created_at)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    Ok(id)
}

async fn a_usage_metric(
    tx: &SharedTx<'_>,
    deployment: Uuid,
    metric: &str,
    bucket_start: DateTime<Utc>,
    value: i64,
) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO usage_metrics (deployment_id, metric, bucket_start, value) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(deployment)
    .bind(metric)
    .bind(bucket_start)
    .bind(value)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    Ok(())
}

async fn a_tier(tx: &SharedTx<'_>, code: &str) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO billing_tiers \
         (code, name, monthly_price_minor, offer, features, engines, hostings, availability) \
         VALUES ($1, $1, 0, 'standard', '{}', '{}', '{}', 'available')",
    )
    .bind(code)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    Ok(())
}

async fn a_subscription(
    tx: &SharedTx<'_>,
    seed: &Seed,
    deployment: Uuid,
    tier: &str,
    starts_at: DateTime<Utc>,
    ends_at: Option<DateTime<Utc>>,
    end_reason: Option<&str>,
) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO billing_subscriptions \
         (id, organisation_id, deployment_id, tier_code, monthly_price_minor, offer, features, \
          starts_at, ends_at, end_reason) \
         VALUES ($1, $2, $3, $4, 0, 'standard', '{}', $5, $6, $7)",
    )
    .bind(Uuid::new_v4())
    .bind(seed.organisation)
    .bind(deployment)
    .bind(tier)
    .bind(starts_at)
    .bind(ends_at)
    .bind(end_reason)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    Ok(())
}

async fn a_ticket(
    tx: &SharedTx<'_>,
    seed: &Seed,
    created_at: DateTime<Utc>,
) -> Result<(), CoreError> {
    let id = Uuid::new_v4();
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO support_tickets \
         (id, reference, organisation_id, requester_id, requester_name, scope, category, \
          severity, subject, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, 'requester', 'organisation', 'outage', 'question', 'subject', \
                 $5, $5)",
    )
    .bind(id)
    .bind(format!("ACT-{id}"))
    .bind(seed.organisation)
    .bind(seed.user)
    .bind(created_at)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    Ok(())
}

async fn a_fleet_action(
    tx: &SharedTx<'_>,
    actor_type: &str,
    agent: Option<&str>,
    recorded_at: DateTime<Utc>,
) -> Result<(), CoreError> {
    let subject = (actor_type == "operator").then(|| format!("operator-{}", Uuid::new_v4()));
    let client = (actor_type == "api").then(|| format!("client-{}", Uuid::new_v4()));
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO fleet_audit_log \
         (id, actor_type, actor_subject, actor_client_id, actor_agent_client_id, action, \
          target_location, recorded_at) \
         VALUES ($1, $2, $3, $4, $5, 'location_updated', 'activity-test', $6)",
    )
    .bind(Uuid::new_v4())
    .bind(actor_type)
    .bind(subject)
    .bind(client)
    .bind(agent)
    .bind(recorded_at)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    Ok(())
}

async fn a_first_run(
    tx: &SharedTx<'_>,
    deployment: Uuid,
    first_running_at: DateTime<Utc>,
) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO deployment_first_runs (deployment_id, first_running_at) VALUES ($1, $2)",
    )
    .bind(deployment)
    .bind(first_running_at)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    Ok(())
}

#[tokio::test]
async fn sign_ins_and_requests_sum_the_usage_metrics_per_bucket() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let seed = seed(&tx).await?;
        let first = a_deployment(&tx, &seed, from()).await?;
        let second = a_deployment(&tx, &seed, from()).await?;
        let minute = Duration::minutes(1);
        for (deployment, metric, offset, value) in [
            (first, "logins", -minute, 100),
            (first, "logins", Duration::zero(), 1),
            (second, "logins", minute, 2),
            (first, "logins", Duration::hours(2) + minute * 59, 4),
            (first, "logins", Duration::hours(3), 1000),
            (first, "requests", minute, 10),
            (second, "requests", minute * 2, 20),
        ] {
            a_usage_metric(&tx, deployment, metric, from() + offset, value).await?;
        }
        let repository = PostgresActivityRepository::new(&tx);

        let sign_ins = repository.series(MetricKey::SignIns, window()).await?;
        let requests = repository.series(MetricKey::Requests, window()).await?;

        assert_eq!(values(sign_ins), vec![(0, 3), (2, 4)]);
        assert_eq!(values(requests), vec![(0, 30)]);
        assert_eq!(
            repository
                .total(MetricKey::SignIns, from(), from() + Duration::hours(3))
                .await?,
            7
        );
        assert_eq!(
            repository
                .total(MetricKey::SignIns, from() - Duration::hours(3), from())
                .await?,
            100
        );
        Ok(())
    })
    .await;

    outcome.unwrap();
}

#[tokio::test]
async fn active_users_takes_the_latest_count_of_each_deployment() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let seed = seed(&tx).await?;
        let first = a_deployment(&tx, &seed, from()).await?;
        let second = a_deployment(&tx, &seed, from()).await?;
        let minute = Duration::minutes(1);
        for (deployment, offset, value) in [
            (first, Duration::zero(), 5),
            (first, minute * 30, 8),
            (second, minute * 10, 3),
            (first, Duration::hours(1) + minute, 6),
            (first, -minute, 50),
            (first, Duration::hours(3), 70),
        ] {
            a_usage_metric(&tx, deployment, "active_users", from() + offset, value).await?;
        }
        let repository = PostgresActivityRepository::new(&tx);

        let series = repository.series(MetricKey::ActiveUsers, window()).await?;
        let total = repository
            .total(MetricKey::ActiveUsers, from(), from() + Duration::hours(3))
            .await?;
        let previous = repository
            .total(MetricKey::ActiveUsers, from() - Duration::hours(3), from())
            .await?;

        assert_eq!(values(series), vec![(0, 11), (1, 6)]);
        assert_eq!(total, 9);
        assert_eq!(previous, 50);
        Ok(())
    })
    .await;

    outcome.unwrap();
}

#[tokio::test]
async fn deployments_created_counts_the_earliest_subscription_of_each_deployment() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let seed = seed(&tx).await?;
        a_tier(&tx, "activity-tier").await?;
        let hour = Duration::hours(1);
        let changed = Uuid::new_v4();
        let before = Uuid::new_v4();
        let boundary = Uuid::new_v4();
        let inside = Uuid::new_v4();
        a_subscription(
            &tx,
            &seed,
            changed,
            "activity-tier",
            from() + hour,
            Some(from() + hour * 2),
            Some("tier_change"),
        )
        .await?;
        a_subscription(
            &tx,
            &seed,
            changed,
            "activity-tier",
            from() + hour * 2,
            None,
            None,
        )
        .await?;
        a_subscription(
            &tx,
            &seed,
            before,
            "activity-tier",
            from() - Duration::seconds(1),
            Some(from() + hour),
            Some("tier_change"),
        )
        .await?;
        a_subscription(
            &tx,
            &seed,
            before,
            "activity-tier",
            from() + hour,
            None,
            None,
        )
        .await?;
        a_subscription(
            &tx,
            &seed,
            boundary,
            "activity-tier",
            from() + hour * 3,
            None,
            None,
        )
        .await?;
        a_subscription(&tx, &seed, inside, "activity-tier", from(), None, None).await?;
        let repository = PostgresActivityRepository::new(&tx);

        let series = repository
            .series(MetricKey::DeploymentsCreated, window())
            .await?;
        let total = repository
            .total(MetricKey::DeploymentsCreated, from() - hour * 3, from())
            .await?;

        assert_eq!(values(series), vec![(0, 1), (1, 1)]);
        assert_eq!(total, 1);
        Ok(())
    })
    .await;

    outcome.unwrap();
}

#[tokio::test]
async fn support_tickets_counts_the_tickets_created_in_the_range() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let seed = seed(&tx).await?;
        for created_at in [
            from() - Duration::seconds(1),
            from(),
            from() + Duration::minutes(5),
            from() + Duration::hours(2),
            from() + Duration::hours(3),
        ] {
            a_ticket(&tx, &seed, created_at).await?;
        }
        let repository = PostgresActivityRepository::new(&tx);

        let series = repository
            .series(MetricKey::SupportTickets, window())
            .await?;
        let total = repository
            .total(
                MetricKey::SupportTickets,
                from(),
                from() + Duration::hours(3),
            )
            .await?;

        assert_eq!(values(series), vec![(0, 2), (2, 1)]);
        assert_eq!(total, 3);
        Ok(())
    })
    .await;

    outcome.unwrap();
}

#[tokio::test]
async fn failed_provisions_counts_the_build_failures_by_their_end() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let seed = seed(&tx).await?;
        a_tier(&tx, "activity-tier").await?;
        let start = from() - Duration::days(1);
        for (ends_at, reason) in [
            (from() - Duration::seconds(1), "build_failure"),
            (from() + Duration::minutes(10), "build_failure"),
            (from() + Duration::hours(1), "build_failure"),
            (from() + Duration::minutes(20), "deletion"),
            (from() + Duration::hours(3), "build_failure"),
        ] {
            a_subscription(
                &tx,
                &seed,
                Uuid::new_v4(),
                "activity-tier",
                start,
                Some(ends_at),
                Some(reason),
            )
            .await?;
        }
        let repository = PostgresActivityRepository::new(&tx);

        let series = repository
            .series(MetricKey::FailedProvisions, window())
            .await?;
        let total = repository
            .total(
                MetricKey::FailedProvisions,
                from() - Duration::hours(3),
                from(),
            )
            .await?;

        assert_eq!(values(series), vec![(0, 1), (1, 1)]);
        assert_eq!(total, 1);
        Ok(())
    })
    .await;

    outcome.unwrap();
}

#[tokio::test]
async fn staff_actions_count_the_operators_and_their_agents_only() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        a_fleet_action(&tx, "operator", None, from() - Duration::seconds(1)).await?;
        a_fleet_action(&tx, "operator", None, from()).await?;
        a_fleet_action(
            &tx,
            "operator",
            Some("agent"),
            from() + Duration::minutes(1),
        )
        .await?;
        a_fleet_action(&tx, "api", None, from() + Duration::minutes(2)).await?;
        a_fleet_action(&tx, "system", None, from() + Duration::minutes(3)).await?;
        a_fleet_action(&tx, "operator", None, from() + Duration::hours(1)).await?;
        a_fleet_action(&tx, "operator", None, from() + Duration::hours(3)).await?;
        let repository = PostgresActivityRepository::new(&tx);

        let series = repository.series(MetricKey::StaffActions, window()).await?;
        let total = repository
            .total(MetricKey::StaffActions, from(), from() + Duration::hours(3))
            .await?;

        assert_eq!(values(series), vec![(0, 2), (1, 1)]);
        assert_eq!(total, 3);
        Ok(())
    })
    .await;

    outcome.unwrap();
}

#[tokio::test]
async fn provisioning_is_the_median_time_to_first_run_of_each_bucket() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let seed = seed(&tx).await?;
        let seconds = Duration::seconds;
        let minutes = Duration::minutes;
        for (duration, first_running_at) in [
            (seconds(100), from() + minutes(1)),
            (seconds(300), from() + minutes(2)),
            (seconds(1000), from() + minutes(3)),
            (seconds(5), from() + Duration::hours(1)),
            (seconds(7), from() + Duration::hours(1) + minutes(1)),
            (seconds(9999), from() - Duration::seconds(1)),
            (seconds(9999), from() + Duration::hours(3)),
        ] {
            let deployment = a_deployment(&tx, &seed, first_running_at - duration).await?;
            a_first_run(&tx, deployment, first_running_at).await?;
        }
        a_first_run(&tx, Uuid::new_v4(), from() + minutes(4)).await?;
        let repository = PostgresActivityRepository::new(&tx);

        let series = repository.provisioning_series(window()).await?;
        let median = repository
            .provisioning_median(from(), from() + Duration::hours(3))
            .await?;
        let empty = repository
            .provisioning_median(from() + Duration::hours(2), from() + Duration::hours(3))
            .await?;

        assert_eq!(values(series), vec![(0, 300), (1, 6)]);
        assert_eq!(median, Some(100));
        assert_eq!(empty, None);
        Ok(())
    })
    .await;

    outcome.unwrap();
}

#[tokio::test]
async fn a_first_run_older_than_the_checks_it_was_read_from_has_no_date() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let seed = seed(&tx).await?;
        let filled: DateTime<Utc> = sqlx::query_scalar(
            "SELECT installed_on FROM _sqlx_migrations WHERE version = 20270101000007",
        )
        .fetch_one(&mut ***tx.lock().await)
        .await
        .map_err(map_err)?;
        let days = Duration::days;

        let mut kept = Vec::new();
        for (created_at, first_running_at) in [
            (filled - days(40), filled - days(31)),
            (filled - days(20), filled - days(19)),
            (filled - days(40), filled + days(1)),
        ] {
            let deployment = a_deployment(&tx, &seed, created_at).await?;
            a_first_run(&tx, deployment, first_running_at).await?;
            kept.push(deployment);
        }

        let mut guard = tx.lock().await;
        sqlx::raw_sql(include_str!(
            "../../autharie-core/migrations/20270101000021_unknown_first_runs.up.sql"
        ))
        .execute(&mut ***guard)
        .await
        .map_err(map_err)?;

        let mut dated = Vec::new();
        for deployment in kept {
            let known: bool = sqlx::query_scalar(
                "SELECT first_running_at IS NOT NULL FROM deployment_first_runs \
                 WHERE deployment_id = $1",
            )
            .bind(deployment)
            .fetch_one(&mut ***guard)
            .await
            .map_err(map_err)?;
            dated.push(known);
        }

        assert_eq!(dated, [false, true, true]);
        Ok(())
    })
    .await;

    outcome.unwrap();
}

#[tokio::test]
async fn the_snapshot_can_start_a_read_only_transaction() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        PostgresActivityRepository::new(&tx).snapshot().await
    })
    .await;

    outcome.unwrap();
}
