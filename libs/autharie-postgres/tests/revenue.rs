use autharie_domain::{
    CoreError,
    organisation::OrganisationId,
    revenue::{
        EventKind, Revenue, RevenueInputs, RevenueWindow, SeriesPoint, ports::RevenueRepository,
        series_instants,
    },
};
use autharie_persistence::{SharedTx, in_scratch_tx};
use autharie_postgres::revenue::PostgresRevenueRepository;
use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

mod support;
use support::pool;

fn map_err(e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: e.to_string(),
    }
}

async fn a_tier(
    tx: &SharedTx<'_>,
    code: &str,
    price: i64,
    availability: &str,
) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO billing_tiers \
         (code, name, monthly_price_minor, offer, features, engines, hostings, availability) \
         VALUES ($1, $2, $3, 'standard', '{}', '{}', '{}', $4)",
    )
    .bind(code)
    .bind(format!("Tier {code}"))
    .bind(price)
    .bind(availability)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    Ok(())
}

async fn an_organisation(tx: &SharedTx<'_>, name: &str) -> Result<OrganisationId, CoreError> {
    let organisation_id = OrganisationId(Uuid::new_v4());
    let user_id = Uuid::new_v4();

    let mut guard = tx.lock().await;
    sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'revenue', $3)")
        .bind(user_id)
        .bind(format!("{user_id}@revenue.test"))
        .bind(user_id.to_string())
        .execute(&mut ***guard)
        .await
        .map_err(map_err)?;

    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, \
          max_storage_gb, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, 'active', 'free', 5, 5, 5, now(), now())",
    )
    .bind(organisation_id.0)
    .bind(name)
    .bind(organisation_id.0.to_string())
    .bind(user_id)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;

    Ok(organisation_id)
}

async fn a_subscription_never_run(
    tx: &SharedTx<'_>,
    organisation: OrganisationId,
    deployment: Uuid,
    tier: &str,
    price: i64,
    starts_at: DateTime<Utc>,
    ends_at: Option<DateTime<Utc>>,
) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO billing_subscriptions \
         (id, organisation_id, deployment_id, tier_code, monthly_price_minor, offer, features, \
          starts_at, ends_at) \
         VALUES ($1, $2, $3, $4, $5, 'standard', '{}', $6, $7)",
    )
    .bind(Uuid::new_v4())
    .bind(organisation.0)
    .bind(deployment)
    .bind(tier)
    .bind(price)
    .bind(starts_at)
    .bind(ends_at)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    Ok(())
}

async fn deleted_by_the_customer(tx: &SharedTx<'_>, deployment: Uuid) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query(
        "UPDATE billing_subscriptions SET end_reason = 'deletion' WHERE deployment_id = $1",
    )
    .bind(deployment)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    Ok(())
}

async fn a_first_run(
    tx: &SharedTx<'_>,
    deployment: Uuid,
    at: DateTime<Utc>,
) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO deployment_first_runs (deployment_id, first_running_at) \
         VALUES ($1, $2) ON CONFLICT (deployment_id) DO NOTHING",
    )
    .bind(deployment)
    .bind(at)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    Ok(())
}

async fn a_subscription(
    tx: &SharedTx<'_>,
    organisation: OrganisationId,
    deployment: Uuid,
    tier: &str,
    price: i64,
    starts_at: DateTime<Utc>,
    ends_at: Option<DateTime<Utc>>,
) -> Result<(), CoreError> {
    a_first_run(tx, deployment, starts_at).await?;
    a_subscription_never_run(
        tx,
        organisation,
        deployment,
        tier,
        price,
        starts_at,
        ends_at,
    )
    .await
}

async fn a_failed_statement(
    tx: &SharedTx<'_>,
    organisation: OrganisationId,
    total: i64,
    updated_at: DateTime<Utc>,
) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO billing_statements \
         (id, organisation_id, period, status, total_minor, updated_at) \
         VALUES ($1, $2, '2026-11', 'payment_failed', $3, $4)",
    )
    .bind(Uuid::new_v4())
    .bind(organisation.0)
    .bind(total)
    .bind(updated_at)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;
    Ok(())
}

#[tokio::test]
async fn revenue_is_read_from_the_subscriptions_and_the_statements() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let repository = PostgresRevenueRepository::new(&tx);
        let as_of = Utc::now();
        let window = RevenueWindow::Days30;
        let from = window.start(as_of);

        let baseline = repository.figures_at(as_of).await?;
        let baseline_previous = repository.figures_at(from).await?;

        let tag = Uuid::new_v4().simple().to_string();
        let free = format!("free-{tag}");
        let pro = format!("pro-{tag}");
        let max = format!("max-{tag}");
        let listed = format!("listed-{tag}");
        let unlisted = format!("unlisted-{tag}");
        a_tier(&tx, &free, 0, "hidden").await?;
        a_tier(&tx, &pro, 900, "hidden").await?;
        a_tier(&tx, &max, 2000, "hidden").await?;
        a_tier(&tx, &listed, 500, "available").await?;
        a_tier(&tx, &unlisted, 500, "hidden").await?;

        let acme = an_organisation(&tx, "Acme").await?;
        let globex = an_organisation(&tx, "Globex").await?;
        let initech = an_organisation(&tx, "Initech").await?;

        let upgraded = Uuid::new_v4();
        let stopped = Uuid::new_v4();
        let started = Uuid::new_v4();
        let freebie = Uuid::new_v4();
        let day = |days: i64| as_of - Duration::days(days);

        a_subscription(&tx, acme, upgraded, &pro, 900, day(60), Some(day(10))).await?;
        a_subscription(&tx, acme, upgraded, &max, 2000, day(10), None).await?;
        a_subscription(&tx, globex, stopped, &pro, 900, day(60), Some(day(5))).await?;
        a_subscription(&tx, globex, stopped, &free, 0, day(5), None).await?;
        a_subscription(&tx, initech, started, &pro, 900, day(3), None).await?;
        a_subscription(&tx, initech, freebie, &free, 0, day(40), None).await?;
        a_failed_statement(&tx, globex, 4200, day(2)).await?;

        let current = repository.figures_at(as_of).await?;
        assert_eq!(current.mrr_minor - baseline.mrr_minor, 2900);
        assert_eq!(current.customers - baseline.customers, 2);

        let previous = repository.figures_at(from).await?;
        assert_eq!(previous.mrr_minor - baseline_previous.mrr_minor, 1800);
        assert_eq!(previous.customers - baseline_previous.customers, 2);

        let offers = repository.offers_at(as_of).await?;
        let offer = |code: &str| offers.iter().find(|offer| offer.tier_code == code);
        let pro_offer = offer(&pro).expect("a paying tier is listed");
        assert_eq!(pro_offer.subscriptions, 1);
        assert_eq!(pro_offer.customers, 1);
        assert_eq!(pro_offer.mrr_minor, 900);
        assert_eq!(pro_offer.monthly_price_minor, 900);
        assert_eq!(pro_offer.name, format!("Tier {pro}"));
        assert_eq!(offer(&max).expect("a paying tier").mrr_minor, 2000);
        let listed_offer = offer(&listed).expect("a selectable tier without sales is listed");
        assert_eq!(listed_offer.subscriptions, 0);
        assert_eq!(listed_offer.mrr_minor, 0);
        assert!(offer(&unlisted).is_none());
        assert!(offer(&free).is_none());

        let instants: Vec<_> = series_instants(as_of, window)
            .iter()
            .map(|(_, instant)| *instant)
            .collect();
        let over = repository.figures_over(&instants).await?;
        assert_eq!(over.len(), 31);
        assert_eq!(*over.last().unwrap(), current);

        let subscriptions = repository.subscriptions_around(from, as_of).await?;
        let failed = repository.failed_payments(from, as_of, 20).await?;
        assert!(failed.iter().any(|payment| {
            payment.organisation_id == globex
                && payment.organisation_name == "Globex"
                && payment.total_minor == 4200
        }));

        let series = series_instants(as_of, window)
            .into_iter()
            .zip(over)
            .map(|((date, _), figures)| SeriesPoint {
                date,
                mrr_minor: figures.mrr_minor,
                customers: figures.customers,
            })
            .collect();
        let revenue = Revenue::assemble(RevenueInputs {
            as_of,
            window,
            current,
            previous,
            offers,
            series,
            subscriptions,
            failed,
        });

        assert_eq!(revenue.movement.new_minor, 900);
        assert_eq!(revenue.movement.expansion_minor, 1100);
        assert_eq!(revenue.movement.contraction_minor, 0);
        assert_eq!(revenue.movement.churn_minor, 900);

        let ours: Vec<_> = revenue
            .events
            .iter()
            .filter(|event| [acme, globex, initech].contains(&event.organisation_id))
            .map(|event| {
                (
                    event.kind,
                    event.organisation_name.as_str(),
                    event.amount_minor,
                )
            })
            .collect();
        assert_eq!(
            ours,
            [
                (EventKind::PaymentFailed, "Globex", -4200),
                (EventKind::New, "Initech", 900),
                (EventKind::Ended, "Globex", -900),
                (EventKind::Changed, "Acme", 1100),
            ]
        );
        assert!(
            revenue
                .events
                .windows(2)
                .all(|pair| pair[0].at >= pair[1].at)
        );

        Ok(())
    })
    .await;

    outcome.expect("the transaction ran");
}

#[tokio::test]
async fn a_failed_payment_outside_the_window_or_of_another_status_is_ignored() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let repository = PostgresRevenueRepository::new(&tx);
        let as_of = Utc::now();
        let from = RevenueWindow::Days30.start(as_of);

        let organisation = an_organisation(&tx, "Hooli").await?;
        a_failed_statement(&tx, organisation, 100, from - Duration::days(1)).await?;
        {
            let mut guard = tx.lock().await;
            sqlx::query(
                "INSERT INTO billing_statements \
                 (id, organisation_id, period, status, total_minor, updated_at) \
                 VALUES ($1, $2, '2026-10', 'paid', 300, $3)",
            )
            .bind(Uuid::new_v4())
            .bind(organisation.0)
            .bind(as_of - Duration::days(1))
            .execute(&mut ***guard)
            .await
            .map_err(map_err)?;
        }

        let failed = repository.failed_payments(from, as_of, 20).await?;

        assert!(
            failed
                .iter()
                .all(|payment| payment.organisation_id != organisation)
        );
        Ok(())
    })
    .await;

    outcome.expect("the transaction ran");
}

#[tokio::test]
async fn a_deleted_organisation_has_no_name() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let repository = PostgresRevenueRepository::new(&tx);
        let as_of = Utc::now();
        let from = RevenueWindow::Days30.start(as_of);
        let tier = format!("t-{}", Uuid::new_v4().simple());
        a_tier(&tx, &tier, 900, "hidden").await?;

        let organisation = an_organisation(&tx, "Gone").await?;
        a_subscription(
            &tx,
            organisation,
            Uuid::new_v4(),
            &tier,
            900,
            as_of - Duration::days(2),
            None,
        )
        .await?;
        a_failed_statement(&tx, organisation, 900, as_of - Duration::days(1)).await?;
        {
            let mut guard = tx.lock().await;
            sqlx::query("UPDATE organisations SET deleted_at = now() WHERE id = $1")
                .bind(organisation.0)
                .execute(&mut ***guard)
                .await
                .map_err(map_err)?;
        }

        let subscriptions = repository.subscriptions_around(from, as_of).await?;
        let failed = repository.failed_payments(from, as_of, 20).await?;

        assert!(
            subscriptions
                .iter()
                .filter(|row| row.organisation_id == organisation)
                .all(|row| row.organisation_name.is_empty())
        );
        assert!(
            failed
                .iter()
                .filter(|payment| payment.organisation_id == organisation)
                .all(|payment| payment.organisation_name.is_empty())
        );
        assert!(
            failed
                .iter()
                .any(|payment| payment.organisation_id == organisation)
        );
        Ok(())
    })
    .await;

    outcome.expect("the transaction ran");
}

#[tokio::test]
async fn a_deployment_that_never_ran_is_not_revenue() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let repository = PostgresRevenueRepository::new(&tx);
        let as_of = Utc::now();
        let window = RevenueWindow::Days30;
        let from = window.start(as_of);

        let baseline = repository.figures_at(as_of).await?;
        let tag = Uuid::new_v4().simple().to_string();
        let tier = format!("never-{tag}");
        a_tier(&tx, &tier, 900, "hidden").await?;
        let organisation = an_organisation(&tx, "Waiting").await?;
        a_subscription_never_run(
            &tx,
            organisation,
            Uuid::new_v4(),
            &tier,
            900,
            as_of - Duration::days(3),
            None,
        )
        .await?;
        let deleted = Uuid::new_v4();
        a_subscription_never_run(
            &tx,
            organisation,
            deleted,
            &tier,
            900,
            as_of - Duration::days(20),
            Some(as_of - Duration::days(10)),
        )
        .await?;
        deleted_by_the_customer(&tx, deleted).await?;

        let current = repository.figures_at(as_of).await?;
        assert_eq!(current, baseline);

        let offers = repository.offers_at(as_of).await?;
        assert!(offers.iter().all(|offer| offer.tier_code != tier));

        let instants: Vec<_> = series_instants(as_of, window)
            .iter()
            .map(|(_, instant)| *instant)
            .collect();
        let over = repository.figures_over(&instants).await?;
        assert_eq!(*over.last().unwrap(), baseline);

        let subscriptions = repository.subscriptions_around(from, as_of).await?;
        assert!(
            subscriptions
                .iter()
                .all(|row| row.organisation_id != organisation)
        );
        Ok(())
    })
    .await;

    outcome.expect("the transaction ran");
}

#[tokio::test]
async fn a_deleted_deployment_that_never_ran_is_neither_churn_nor_new_beside_one_that_did() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let repository = PostgresRevenueRepository::new(&tx);
        let as_of = Utc::now();
        let window = RevenueWindow::Days30;
        let from = window.start(as_of);

        let tier = format!("recreated-{}", Uuid::new_v4().simple());
        a_tier(&tx, &tier, 900, "hidden").await?;
        let organisation = an_organisation(&tx, "Recreator").await?;

        let deleted = Uuid::new_v4();
        a_subscription_never_run(
            &tx,
            organisation,
            deleted,
            &tier,
            900,
            as_of - Duration::days(4),
            Some(as_of - Duration::days(3)),
        )
        .await?;
        deleted_by_the_customer(&tx, deleted).await?;
        a_subscription(
            &tx,
            organisation,
            Uuid::new_v4(),
            &tier,
            900,
            as_of - Duration::days(3),
            None,
        )
        .await?;

        let current = repository.figures_at(as_of).await?;
        let previous = repository.figures_at(from).await?;
        let subscriptions = repository.subscriptions_around(from, as_of).await?;
        let revenue = Revenue::assemble(RevenueInputs {
            as_of,
            window,
            current,
            previous,
            offers: Vec::new(),
            series: Vec::new(),
            subscriptions,
            failed: Vec::new(),
        });

        let ours: Vec<_> = revenue
            .events
            .iter()
            .filter(|event| event.organisation_id == organisation)
            .map(|event| (event.kind, event.amount_minor))
            .collect();
        assert_eq!(ours, [(EventKind::New, 900)]);
        assert!(revenue.movement.new_minor >= 900);
        assert_eq!(revenue.movement.churn_minor, 0);
        Ok(())
    })
    .await;

    outcome.expect("the transaction ran");
}
