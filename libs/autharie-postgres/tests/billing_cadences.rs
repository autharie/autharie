use autharie_domain::{
    CoreError,
    billing::{BillingCadence, BillingPeriod, CadenceSchedule, ports::BillingCadenceRepository},
    organisation::OrganisationId,
};
use autharie_persistence::in_scratch_tx;
use autharie_postgres::billing::PostgresBillingCadenceRepository;
use sqlx::{
    PgPool,
    migrate::Migrator,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use uuid::Uuid;

mod support;
use support::pool;

const BEFORE_CADENCE: i64 = 20270101000001;

fn map_err(e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: e.to_string(),
    }
}

fn period(year: i32, month: u32) -> BillingPeriod {
    BillingPeriod::new(year, month).unwrap()
}

fn organisation() -> OrganisationId {
    OrganisationId(Uuid::new_v4())
}

async fn in_scratch<T>(
    pool: &PgPool,
    work: impl AsyncFnOnce(PostgresBillingCadenceRepository<'_>) -> Result<T, CoreError>,
) -> T {
    in_scratch_tx(pool, map_err, async |tx| {
        work(PostgresBillingCadenceRepository::new(&tx)).await
    })
    .await
    .expect("the scratch transaction ran")
}

async fn insert_organisation(pool: &PgPool) -> OrganisationId {
    let user = Uuid::new_v4();
    let organisation = Uuid::new_v4();

    sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'cadence', $3)")
        .bind(user)
        .bind(format!("{user}@cadence.test"))
        .bind(user.to_string())
        .execute(pool)
        .await
        .expect("a user");
    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, max_storage_gb) \
         VALUES ($1, 'cadence', $2, $3, 'active', 'free', 10, 10, 10)",
    )
    .bind(organisation)
    .bind(organisation.to_string())
    .bind(user)
    .execute(pool)
    .await
    .expect("an organisation");

    OrganisationId(organisation)
}

async fn cadence_in_force(
    pool: &PgPool,
    organisation: OrganisationId,
    at: BillingPeriod,
) -> BillingCadence {
    in_scratch(pool, async |cadences| {
        cadences.in_force(&organisation, at).await
    })
    .await
}

/// @spec-cadence-9
#[tokio::test]
async fn an_organisation_created_after_the_migration_closes_monthly_and_an_older_one_hourly() {
    let Some(admin) = pool().await else {
        return;
    };

    let name = format!("billing_cadence_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE DATABASE {name}"))
        .execute(&admin)
        .await
        .expect("a scratch database can be created");

    let options: PgConnectOptions = (*admin.connect_options()).clone().database(&name);
    let scratch = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await
        .expect("the scratch database is reachable");

    let migrator: Migrator = sqlx::migrate!("../autharie-core/migrations");
    migrator.run(&scratch).await.expect("migrated");
    migrator
        .undo(&scratch, BEFORE_CADENCE)
        .await
        .expect("undone");
    let before = insert_organisation(&scratch).await;
    migrator.run(&scratch).await.expect("migrated again");
    let after = insert_organisation(&scratch).await;

    let december = period(2026, 12);
    let hourly_before = cadence_in_force(&scratch, before, december).await;
    let monthly_after = cadence_in_force(&scratch, after, december).await;
    let rows_after: i64 =
        sqlx::query_scalar("SELECT count(*) FROM billing_cadences WHERE organisation_id = $1")
            .bind(after.0)
            .fetch_one(&scratch)
            .await
            .expect("a count");

    scratch.close().await;
    sqlx::query(&format!("DROP DATABASE {name} WITH (FORCE)"))
        .execute(&admin)
        .await
        .expect("the scratch database can be dropped");

    assert_eq!(hourly_before, BillingCadence::Hourly);
    assert_eq!(monthly_after, BillingCadence::Monthly);
    assert_eq!(rows_after, 0);
}

/// @spec-cadence-10
#[tokio::test]
async fn a_switch_set_in_december_applies_from_january_and_december_keeps_its_cadence() {
    let Some(pool) = pool().await else {
        return;
    };
    let organisation = organisation();

    let (december, january, schedule) = in_scratch(&pool, async |cadences| {
        cadences
            .schedule(&organisation, BillingCadence::Hourly, period(2000, 1))
            .await?;
        cadences
            .schedule(&organisation, BillingCadence::Monthly, period(2027, 1))
            .await?;

        Ok((
            cadences.in_force(&organisation, period(2026, 12)).await?,
            cadences.in_force(&organisation, period(2027, 1)).await?,
            cadences.of(&organisation, period(2026, 12)).await?,
        ))
    })
    .await;

    assert_eq!(december, BillingCadence::Hourly);
    assert_eq!(january, BillingCadence::Monthly);
    assert_eq!(
        schedule,
        CadenceSchedule {
            current: BillingCadence::Hourly,
            next: Some((BillingCadence::Monthly, period(2027, 1))),
        }
    );
}

/// @spec-cadence-11
#[tokio::test]
async fn setting_back_the_cadence_in_force_leaves_no_switch_pending() {
    let Some(pool) = pool().await else {
        return;
    };
    let organisation = organisation();

    let (january, schedule, later) = in_scratch(&pool, async |cadences| {
        cadences
            .schedule(&organisation, BillingCadence::Hourly, period(2000, 1))
            .await?;
        cadences
            .schedule(&organisation, BillingCadence::Monthly, period(2027, 1))
            .await?;
        cadences
            .schedule(&organisation, BillingCadence::Hourly, period(2027, 1))
            .await?;

        Ok((
            cadences.in_force(&organisation, period(2027, 1)).await?,
            cadences.of(&organisation, period(2026, 12)).await?,
            cadences.of(&organisation, period(2027, 6)).await?,
        ))
    })
    .await;

    assert_eq!(january, BillingCadence::Hourly);
    assert_eq!(
        schedule,
        CadenceSchedule {
            current: BillingCadence::Hourly,
            next: None,
        }
    );
    assert_eq!(later.next, None);
}

#[tokio::test]
async fn an_organisation_with_no_row_is_monthly_and_scheduling_the_default_stores_nothing() {
    let Some(pool) = pool().await else {
        return;
    };
    let organisation = organisation();

    let (current, schedule) = in_scratch(&pool, async |cadences| {
        cadences
            .schedule(&organisation, BillingCadence::Monthly, period(2027, 1))
            .await?;

        Ok((
            cadences.in_force(&organisation, period(2026, 12)).await?,
            cadences.of(&organisation, period(2026, 12)).await?,
        ))
    })
    .await;

    assert_eq!(current, BillingCadence::Monthly);
    assert_eq!(schedule.next, None);
}

#[tokio::test]
async fn scheduling_twice_for_the_same_period_keeps_the_last_word() {
    let Some(pool) = pool().await else {
        return;
    };
    let organisation = organisation();

    let schedule = in_scratch(&pool, async |cadences| {
        cadences
            .schedule(&organisation, BillingCadence::Hourly, period(2027, 1))
            .await?;
        cadences
            .schedule(&organisation, BillingCadence::Hourly, period(2027, 1))
            .await?;

        cadences.of(&organisation, period(2026, 12)).await
    })
    .await;

    assert_eq!(
        schedule.next,
        Some((BillingCadence::Hourly, period(2027, 1)))
    );
}
