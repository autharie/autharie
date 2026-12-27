use autharie_domain::{
    CoreError,
    oncall::{
        links::OperatorSubject,
        schedule::{
            Handover, Override, OverrideId, Role, Rotation, ShiftDays, Swap, SwapId,
            ports::ScheduleRepository,
        },
    },
};
use autharie_persistence::with_tx;
use autharie_postgres::oncall::PostgresOncallScheduleRepository;
use chrono::{DateTime, Duration, NaiveDate, SubsecRound, Utc};
use sqlx::PgPool;
use std::str::FromStr;
use uuid::Uuid;

mod support;
use support::pool;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn now() -> DateTime<Utc> {
    Utc::now().trunc_subsecs(6)
}

fn map_err(e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: e.to_string(),
    }
}

fn subject(name: &str) -> OperatorSubject {
    OperatorSubject::from_str(name).expect("a subject")
}

fn rotation(names: &[&str]) -> Rotation {
    Rotation::new(
        names.iter().map(|name| subject(name)).collect(),
        ShiftDays::try_from(7).expect("days"),
        Handover::parse("monday", "10:00", "Europe/Paris").expect("handover"),
        NaiveDate::from_ymd_opt(2027, 3, 1).expect("date"),
    )
    .expect("rotation")
}

async fn reset(pool: &PgPool) {
    for table in ["oncall_swaps", "oncall_overrides", "oncall_rotation"] {
        sqlx::query(&format!("DELETE FROM {table}"))
            .execute(pool)
            .await
            .expect("table cleared");
    }
}

async fn insert_rotation(
    pool: &PgPool,
    members: &str,
    days: i16,
    weekday: i16,
) -> Result<(), sqlx::Error> {
    sqlx::query(&format!(
        "INSERT INTO oncall_rotation (id, members, shift_days, handover_weekday, handover_time,
                                      handover_zone, starts_on, updated_at)
         VALUES (TRUE, {members}, {days}, {weekday}, '10:00', 'Europe/Paris', '2027-03-01', now())"
    ))
    .execute(pool)
    .await
    .map(drop)
}

async fn insert_override(
    pool: &PgPool,
    role: &str,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    reason: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO oncall_overrides (id, role, subject, starts_at, ends_at, reason, created_by, created_at)
         VALUES ($1, $2, 'carol', $3, $4, $5, 'admin', $3)",
    )
    .bind(Uuid::new_v4())
    .bind(role)
    .bind(starts_at)
    .bind(ends_at)
    .bind(reason)
    .execute(pool)
    .await
    .map(drop)
}

async fn insert_swap(
    pool: &PgPool,
    state: &str,
    decided_at: Option<DateTime<Utc>>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO oncall_swaps (id, role, shift_starts_at, requester, target, state, created_at, decided_at)
         VALUES ($1, 'primary', $2, 'bob', 'carol', $3, $2, $4)",
    )
    .bind(Uuid::new_v4())
    .bind(now())
    .bind(state)
    .bind(decided_at)
    .execute(pool)
    .await
    .map(drop)
}

#[tokio::test]
async fn there_is_one_rotation_and_saving_replaces_it() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = SERIAL.lock().await;
    reset(&pool).await;

    for names in [&["alice", "bob"][..], &["bob", "carol", "alice"][..]] {
        let saved = rotation(names);
        with_tx(&pool, map_err, async |tx| {
            PostgresOncallScheduleRepository::new(&tx)
                .save_rotation(&saved, now())
                .await
        })
        .await
        .expect("saved");
    }

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM oncall_rotation")
        .fetch_one(&pool)
        .await
        .expect("counted");
    assert_eq!(count, 1);

    let read = with_tx(&pool, map_err, async |tx| {
        PostgresOncallScheduleRepository::new(&tx).rotation().await
    })
    .await
    .expect("read")
    .expect("a rotation");
    assert_eq!(read, rotation(&["bob", "carol", "alice"]));

    let second = sqlx::query(
        "INSERT INTO oncall_rotation (id, members, shift_days, handover_weekday, handover_time,
                                      handover_zone, starts_on, updated_at)
         VALUES (FALSE, ARRAY['a'], 7, 1, '10:00', 'Europe/Paris', '2027-03-01', now())",
    )
    .execute(&pool)
    .await;
    assert!(second.is_err());
    reset(&pool).await;
}

#[tokio::test]
async fn a_rotation_row_refuses_what_the_domain_refuses() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = SERIAL.lock().await;
    reset(&pool).await;

    assert!(
        insert_rotation(&pool, "ARRAY[]::text[]", 7, 1)
            .await
            .is_err()
    );
    assert!(insert_rotation(&pool, "ARRAY['a']", 0, 1).await.is_err());
    assert!(insert_rotation(&pool, "ARRAY['a']", 29, 1).await.is_err());
    assert!(insert_rotation(&pool, "ARRAY['a']", 7, 8).await.is_err());
    assert!(insert_rotation(&pool, "ARRAY['a']", 7, 1).await.is_ok());
    reset(&pool).await;
}

#[tokio::test]
async fn an_override_is_stored_listed_and_deleted() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = SERIAL.lock().await;
    reset(&pool).await;
    let start = now();
    let replacement = Override::new(
        OverrideId(Uuid::new_v4()),
        Role::Secondary,
        subject("carol"),
        start,
        start + Duration::days(2),
        Some("congé"),
        subject("admin"),
    )
    .expect("override");

    let (listed, none_before, deleted) = with_tx(&pool, map_err, async |tx| {
        let repository = PostgresOncallScheduleRepository::new(&tx);
        repository.insert_override(&replacement, start).await?;
        let listed = repository
            .overrides_overlapping(start + Duration::days(1), start + Duration::days(3))
            .await?;
        let none_before = repository
            .overrides_overlapping(start - Duration::days(3), start)
            .await?;
        let deleted = repository.delete_override(replacement.id).await?;
        Ok((listed, none_before, deleted))
    })
    .await
    .expect("round trip");

    assert_eq!(listed, vec![replacement]);
    assert!(none_before.is_empty());
    assert!(deleted);
    reset(&pool).await;
}

#[tokio::test]
async fn an_override_row_refuses_a_bad_period_role_or_reason() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = SERIAL.lock().await;
    reset(&pool).await;
    let start = now();

    assert!(
        insert_override(&pool, "primary", start, start, None)
            .await
            .is_err()
    );
    assert!(
        insert_override(&pool, "primary", start, start - Duration::hours(1), None)
            .await
            .is_err()
    );
    assert!(
        insert_override(&pool, "primary", start, start + Duration::days(57), None)
            .await
            .is_err()
    );
    assert!(
        insert_override(&pool, "tertiary", start, start + Duration::days(1), None)
            .await
            .is_err()
    );
    assert!(
        insert_override(&pool, "primary", start, start + Duration::days(1), Some(""))
            .await
            .is_err()
    );
    assert!(
        insert_override(
            &pool,
            "primary",
            start,
            start + Duration::days(1),
            Some(&"x".repeat(201))
        )
        .await
        .is_err()
    );
    assert!(
        insert_override(
            &pool,
            "primary",
            start,
            start + Duration::days(56),
            Some("ok")
        )
        .await
        .is_ok()
    );
    reset(&pool).await;
}

#[tokio::test]
async fn a_swap_is_stored_and_its_decision_saved() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = SERIAL.lock().await;
    reset(&pool).await;
    let at = now();
    let mut swap = Swap::request(
        SwapId(Uuid::new_v4()),
        Role::Primary,
        at + Duration::days(3),
        subject("bob"),
        subject("carol"),
        at,
    )
    .expect("swap");

    let read = with_tx(&pool, map_err, async |tx| {
        let repository = PostgresOncallScheduleRepository::new(&tx);
        repository.insert_swap(&swap).await?;
        swap.accept(&subject("carol"), at).expect("accepted");
        repository.save_swap(&swap).await?;
        repository.find_swap_for_update(swap.id).await
    })
    .await
    .expect("round trip");

    assert_eq!(read, Some(swap));
    reset(&pool).await;
}

#[tokio::test]
async fn a_swap_row_refuses_an_unknown_state_and_a_decision_without_date() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = SERIAL.lock().await;
    reset(&pool).await;
    let at = now();

    assert!(insert_swap(&pool, "maybe", None).await.is_err());
    assert!(insert_swap(&pool, "accepted", None).await.is_err());
    assert!(insert_swap(&pool, "refused", None).await.is_err());
    assert!(insert_swap(&pool, "pending", Some(at)).await.is_err());
    assert!(insert_swap(&pool, "expired", Some(at)).await.is_err());
    assert!(insert_swap(&pool, "pending", None).await.is_ok());
    assert!(insert_swap(&pool, "expired", None).await.is_ok());
    assert!(insert_swap(&pool, "accepted", Some(at)).await.is_ok());
    reset(&pool).await;
}
