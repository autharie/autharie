use autharie_domain::{
    CoreError,
    billing::{EndReason, StatementStatus},
    organisation::OrganisationId,
    revenue::{OrganisationRevenue, ports::RevenueRepository},
};
use autharie_persistence::{SharedTx, in_scratch_tx};
use autharie_postgres::revenue::PostgresRevenueRepository;
use chrono::{DateTime, Duration, SubsecRound, Utc};
use uuid::Uuid;

mod support;
use support::pool;

fn map_err(e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: e.to_string(),
    }
}

async fn a_tier(tx: &SharedTx<'_>, code: &str, price: i64) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO billing_tiers \
         (code, name, monthly_price_minor, offer, features, engines, hostings, availability) \
         VALUES ($1, $2, $3, 'standard', '{}', '{}', '{}', 'hidden')",
    )
    .bind(code)
    .bind(format!("Tier {code}"))
    .bind(price)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    Ok(())
}

async fn an_organisation(
    tx: &SharedTx<'_>,
    deleted: bool,
) -> Result<(OrganisationId, Uuid), CoreError> {
    let organisation = OrganisationId(Uuid::new_v4());
    let user_id = Uuid::new_v4();

    let mut guard = tx.lock().await;
    sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'revenue', $3)")
        .bind(user_id)
        .bind(format!("{user_id}@organisation-revenue.test"))
        .bind(user_id.to_string())
        .execute(&mut ***guard)
        .await
        .map_err(map_err)?;

    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, \
          max_storage_gb, created_at, updated_at, deleted_at) \
         VALUES ($1, 'Acme', $2, $3, 'active', 'free', 5, 5, 5, now(), now(), \
                 CASE WHEN $4 THEN now() END)",
    )
    .bind(organisation.0)
    .bind(organisation.0.to_string())
    .bind(user_id)
    .bind(deleted)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;

    Ok((organisation, user_id))
}

async fn a_deployment(
    tx: &SharedTx<'_>,
    organisation: OrganisationId,
    owner: Uuid,
    name: &str,
) -> Result<Uuid, CoreError> {
    let deployment = Uuid::new_v4();
    let dataplane = Uuid::new_v4();

    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO data_planes \
         (id, mode, region, status, capacity_cpu_millis, capacity_memory_mib, \
          capacity_storage_gib) \
         VALUES ($1, 'shared', $2, 'active', 8000, 16384, 200)",
    )
    .bind(dataplane)
    .bind(format!("organisation-revenue-{dataplane}"))
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    sqlx::query(
        "INSERT INTO deployments \
         (id, organisation_id, dataplane_id, name, kind, status, namespace, version, \
          created_by, cpu_millis, memory_mib, storage_gib, hostname_slug) \
         VALUES ($1, $2, $3, $4, 'ferriskey', 'running', $7, \
                 '26.0.1', $5, 250, 512, 1, $6)",
    )
    .bind(deployment)
    .bind(organisation.0)
    .bind(dataplane)
    .bind(name)
    .bind(owner)
    .bind(format!("organisation-revenue-{deployment}"))
    .bind(format!("organisation-revenue-{deployment}"))
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    Ok(deployment)
}

async fn a_first_run(tx: &SharedTx<'_>, deployment: Uuid) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO deployment_first_runs (deployment_id, first_running_at) VALUES ($1, now())",
    )
    .bind(deployment)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn a_subscription(
    tx: &SharedTx<'_>,
    organisation: OrganisationId,
    deployment: Uuid,
    tier: &str,
    price: i64,
    starts_at: DateTime<Utc>,
    ends_at: Option<DateTime<Utc>>,
    end_reason: Option<&str>,
) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO billing_subscriptions \
         (id, organisation_id, deployment_id, tier_code, monthly_price_minor, offer, features, \
          starts_at, ends_at, end_reason) \
         VALUES ($1, $2, $3, $4, $5, 'standard', '{}', $6, $7, $8)",
    )
    .bind(Uuid::new_v4())
    .bind(organisation.0)
    .bind(deployment)
    .bind(tier)
    .bind(price)
    .bind(starts_at)
    .bind(ends_at)
    .bind(end_reason)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    Ok(())
}

async fn a_statement(
    tx: &SharedTx<'_>,
    organisation: OrganisationId,
    period: &str,
    status: &str,
    total: i64,
) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO billing_statements \
         (id, organisation_id, period, status, total_minor, hosted_invoice_url) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(Uuid::new_v4())
    .bind(organisation.0)
    .bind(period)
    .bind(status)
    .bind(total)
    .bind((status == "paid").then(|| format!("https://invoice.test/{period}")))
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    Ok(())
}

async fn report(
    repository: &PostgresRevenueRepository<'_>,
    organisation: OrganisationId,
    as_of: DateTime<Utc>,
) -> Result<OrganisationRevenue, CoreError> {
    Ok(OrganisationRevenue::assemble(
        organisation,
        as_of,
        repository.organisation_statements(organisation).await?,
        repository.organisation_subscriptions(organisation).await?,
    ))
}

#[tokio::test]
async fn a_deployment_that_never_ran_is_listed_but_earns_nothing() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let repository = PostgresRevenueRepository::new(&tx);
        let as_of = Utc::now().trunc_subsecs(6);
        let day = |days: i64| as_of - Duration::days(days);
        let tier = format!("pro-{}", Uuid::new_v4().simple());
        a_tier(&tx, &tier, 900).await?;
        let (organisation, owner) = an_organisation(&tx, false).await?;
        let ran = a_deployment(&tx, organisation, owner, "alpha").await?;
        let idle = a_deployment(&tx, organisation, owner, "beta").await?;
        a_first_run(&tx, ran).await?;
        a_subscription(&tx, organisation, ran, &tier, 900, day(20), None, None).await?;
        a_subscription(&tx, organisation, idle, &tier, 900, day(50), None, None).await?;

        let revenue = report(&repository, organisation, as_of).await?;

        assert_eq!(revenue.mrr_minor, 900);
        assert_eq!(revenue.arr_minor, 10800);
        assert_eq!(revenue.paying_since, Some(day(20)));
        assert_eq!(revenue.subscriptions.len(), 2);
        assert_eq!(revenue.subscriptions[0].deployment_id, ran);
        assert!(revenue.subscriptions[0].ran);
        assert_eq!(
            revenue.subscriptions[0].deployment_name.as_deref(),
            Some("alpha")
        );
        assert_eq!(revenue.subscriptions[0].tier_name, format!("Tier {tier}"));
        assert_eq!(revenue.subscriptions[1].deployment_id, idle);
        assert!(!revenue.subscriptions[1].ran);
        Ok(())
    })
    .await;
    outcome.unwrap();
}

#[tokio::test]
async fn an_ended_subscription_is_listed_with_its_reason_but_not_in_the_mrr() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let repository = PostgresRevenueRepository::new(&tx);
        let as_of = Utc::now().trunc_subsecs(6);
        let day = |days: i64| as_of - Duration::days(days);
        let tier = format!("pro-{}", Uuid::new_v4().simple());
        let free = format!("free-{}", Uuid::new_v4().simple());
        a_tier(&tx, &tier, 900).await?;
        a_tier(&tx, &free, 0).await?;
        let (organisation, owner) = an_organisation(&tx, false).await?;
        let deployment = a_deployment(&tx, organisation, owner, "alpha").await?;
        a_first_run(&tx, deployment).await?;
        a_subscription(
            &tx,
            organisation,
            deployment,
            &tier,
            900,
            day(40),
            Some(day(5)),
            Some("tier_change"),
        )
        .await?;
        a_subscription(&tx, organisation, deployment, &free, 0, day(5), None, None).await?;

        let revenue = report(&repository, organisation, as_of).await?;

        assert_eq!(revenue.mrr_minor, 0);
        assert_eq!(revenue.paying_since, Some(day(40)));
        assert_eq!(revenue.subscriptions.len(), 1);
        assert_eq!(revenue.subscriptions[0].ends_at, Some(day(5)));
        assert_eq!(
            revenue.subscriptions[0].end_reason,
            Some(EndReason::TierChange)
        );
        Ok(())
    })
    .await;
    outcome.unwrap();
}

#[tokio::test]
async fn statements_are_summed_by_status_and_listed_newest_period_first() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let repository = PostgresRevenueRepository::new(&tx);
        let (organisation, _) = an_organisation(&tx, false).await?;
        for (period, status, total) in [
            ("2026-01", "paid", 100),
            ("2026-02", "paid", 200),
            ("2026-03", "payment_failed", 10),
            ("2026-04", "uncollectible", 20),
            ("2026-05", "held", 1),
            ("2026-06", "draft", 2),
            ("2026-07", "sent", 4),
            ("2026-08", "zero", 0),
        ] {
            a_statement(&tx, organisation, period, status, total).await?;
        }

        let revenue = report(&repository, organisation, Utc::now()).await?;

        assert_eq!(revenue.collected_minor, 300);
        assert_eq!(revenue.unpaid_minor, 30);
        assert_eq!(revenue.pending_minor, 7);
        assert_eq!(revenue.statements.len(), 8);
        assert_eq!(revenue.statements[0].period, "2026-08");
        assert_eq!(revenue.statements[0].status, StatementStatus::Zero);
        assert_eq!(revenue.statements[7].period, "2026-01");
        assert_eq!(
            revenue.statements[7].hosted_invoice_url.as_deref(),
            Some("https://invoice.test/2026-01")
        );
        assert_eq!(revenue.statements[1].hosted_invoice_url, None);
        Ok(())
    })
    .await;
    outcome.unwrap();
}

#[tokio::test]
async fn another_organisations_rows_are_ignored() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let repository = PostgresRevenueRepository::new(&tx);
        let as_of = Utc::now().trunc_subsecs(6);
        let tier = format!("pro-{}", Uuid::new_v4().simple());
        a_tier(&tx, &tier, 900).await?;
        let (ours, _) = an_organisation(&tx, false).await?;
        let (theirs, owner) = an_organisation(&tx, false).await?;
        let deployment = a_deployment(&tx, theirs, owner, "theirs").await?;
        a_first_run(&tx, deployment).await?;
        a_subscription(
            &tx,
            theirs,
            deployment,
            &tier,
            900,
            as_of - Duration::days(3),
            None,
            None,
        )
        .await?;
        a_statement(&tx, theirs, "2026-01", "paid", 900).await?;

        let revenue = report(&repository, ours, as_of).await?;

        assert_eq!(revenue.mrr_minor, 0);
        assert_eq!(revenue.paying_since, None);
        assert_eq!(revenue.collected_minor, 0);
        assert!(revenue.statements.is_empty());
        assert!(revenue.subscriptions.is_empty());
        Ok(())
    })
    .await;
    outcome.unwrap();
}

#[tokio::test]
async fn a_purged_deployment_has_no_name_but_keeps_its_subscription() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let repository = PostgresRevenueRepository::new(&tx);
        let as_of = Utc::now().trunc_subsecs(6);
        let tier = format!("pro-{}", Uuid::new_v4().simple());
        a_tier(&tx, &tier, 900).await?;
        let (organisation, _) = an_organisation(&tx, false).await?;
        let purged = Uuid::new_v4();
        a_first_run(&tx, purged).await?;
        a_subscription(
            &tx,
            organisation,
            purged,
            &tier,
            900,
            as_of - Duration::days(30),
            Some(as_of - Duration::days(2)),
            Some("deletion"),
        )
        .await?;

        let revenue = report(&repository, organisation, as_of).await?;

        assert_eq!(revenue.subscriptions.len(), 1);
        assert_eq!(revenue.subscriptions[0].deployment_name, None);
        assert!(revenue.subscriptions[0].ran);
        assert_eq!(
            revenue.subscriptions[0].end_reason,
            Some(EndReason::Deletion)
        );
        Ok(())
    })
    .await;
    outcome.unwrap();
}

#[tokio::test]
async fn an_unknown_organisation_does_not_exist_and_a_deleted_one_does() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let repository = PostgresRevenueRepository::new(&tx);
        let (deleted, _) = an_organisation(&tx, true).await?;

        assert!(repository.organisation_exists(deleted).await?);
        assert!(
            !repository
                .organisation_exists(OrganisationId(Uuid::new_v4()))
                .await?
        );
        Ok(())
    })
    .await;
    outcome.unwrap();
}
