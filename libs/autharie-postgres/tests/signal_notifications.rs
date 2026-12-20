use autharie_domain::{
    CoreError,
    deployments::DeploymentId,
    signals::{
        Signal, SignalId, SignalKind, SignalSubject,
        notification::{SignalNotification, SignalNotificationId, Transition},
        ports::{SignalNotificationRepository, SignalRepository},
    },
};
use autharie_persistence::with_tx;
use autharie_postgres::signals::{PostgresSignalNotificationRepository, PostgresSignalRepository};
use chrono::{DateTime, Duration, SubsecRound, Utc};
use sqlx::{Connection, PgConnection, PgPool};
use uuid::Uuid;

mod support;
use support::pool;

const SERIAL_LOCK: i64 = 7_207_120_703;

async fn serial() -> PgConnection {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL was checked by pool()");
    let mut connection = PgConnection::connect(&url).await.expect("a connection");
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(SERIAL_LOCK)
        .execute(&mut connection)
        .await
        .expect("the lock");

    connection
}

macro_rules! pool_or_skip {
    () => {{
        let Some(pool) = pool().await else {
            return;
        };
        (pool, serial().await)
    }};
}

fn map_err(e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: e.to_string(),
    }
}

fn now() -> DateTime<Utc> {
    Utc::now().trunc_subsecs(6)
}

fn unreachable_signal(at: DateTime<Utc>) -> Signal {
    Signal::open(
        SignalId(Uuid::new_v4()),
        SignalKind::DeploymentUnreachable,
        SignalSubject::Deployment {
            id: DeploymentId(Uuid::new_v4()),
        },
        format!("deployment-unreachable-{}", Uuid::new_v4()),
        "Deployment demo did not respond".to_string(),
        at,
    )
}

async fn write(pool: &PgPool, signal: &Signal) {
    with_tx(pool, map_err, async |tx| {
        PostgresSignalRepository::new(&tx)
            .write(signal.clone())
            .await
            .map(drop)
    })
    .await
    .expect("written");
}

async fn close(pool: &PgPool, dedup_key: &str, at: DateTime<Utc>) {
    with_tx(pool, map_err, async |tx| {
        PostgresSignalRepository::new(&tx)
            .close(dedup_key, at)
            .await
            .map(drop)
    })
    .await
    .expect("closed");
}

async fn claim(pool: &PgPool, at: DateTime<Utc>) -> Vec<SignalNotification> {
    with_tx(pool, map_err, async |tx| {
        PostgresSignalNotificationRepository::new(&tx)
            .claim_due(at, 1000, at + Duration::minutes(2))
            .await
    })
    .await
    .expect("claimed")
}

async fn expire(pool: &PgPool, cutoff: DateTime<Utc>) {
    with_tx(pool, map_err, async |tx| {
        PostgresSignalNotificationRepository::new(&tx)
            .expire_older_than(cutoff)
            .await
    })
    .await
    .expect("expired");
}

async fn events(pool: &PgPool, signal: &Signal) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT transition, state FROM signal_notifications WHERE signal_id = $1 ORDER BY created_at, transition DESC",
    )
    .bind(signal.id.0)
    .fetch_all(pool)
    .await
    .expect("events")
}

async fn forget(pool: &PgPool, signals: &[&Signal]) {
    let ids: Vec<Uuid> = signals.iter().map(|signal| signal.id.0).collect();
    sqlx::query("DELETE FROM signals WHERE id = ANY($1)")
        .bind(&ids)
        .execute(pool)
        .await
        .expect("cleanup");
}

fn ours<'a>(
    claimed: &'a [SignalNotification],
    signal: &Signal,
) -> impl Iterator<Item = &'a SignalNotification> {
    let message = signal.message.clone();
    let opened_at = signal.opened_at;
    claimed
        .iter()
        .filter(move |n| n.message == message && n.opened_at == opened_at)
}

/// @spec-dhalert-1
#[tokio::test]
async fn opening_queues_one_notification_and_a_refresh_queues_none() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();
    let signal = unreachable_signal(at);

    write(&pool, &signal).await;
    let mut refreshed = signal.clone();
    refreshed.id = SignalId(Uuid::new_v4());
    refreshed.last_seen_at = at + Duration::seconds(60);
    write(&pool, &refreshed).await;

    let events = events(&pool, &signal).await;
    forget(&pool, &[&signal]).await;

    assert_eq!(events, [("opened".to_string(), "pending".to_string())]);
}

/// @spec-dhalert-2
#[tokio::test]
async fn closing_queues_one_notification_and_closing_again_queues_none() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();
    let signal = unreachable_signal(at);

    write(&pool, &signal).await;
    close(&pool, &signal.dedup_key, at + Duration::minutes(5)).await;
    close(&pool, &signal.dedup_key, at + Duration::minutes(6)).await;

    let events = events(&pool, &signal).await;
    forget(&pool, &[&signal]).await;

    assert_eq!(
        events,
        [
            ("opened".to_string(), "pending".to_string()),
            ("closed".to_string(), "pending".to_string()),
        ]
    );
}

#[tokio::test]
async fn a_claim_carries_what_the_message_needs_and_leases_it() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();
    let signal = unreachable_signal(at);
    write(&pool, &signal).await;

    let first = claim(&pool, at).await;
    let second = claim(&pool, at).await;
    forget(&pool, &[&signal]).await;

    let claimed: Vec<_> = ours(&first, &signal).collect();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].transition, Transition::Opened);
    assert_eq!(claimed[0].kind, SignalKind::DeploymentUnreachable);
    assert_eq!(claimed[0].closed_at, None);
    assert_eq!(
        ours(&second, &signal).count(),
        0,
        "a leased notification is not claimed twice"
    );
}

/// @spec-dhalert-6
#[tokio::test]
async fn a_close_waits_for_its_open() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();
    let signal = unreachable_signal(at);
    write(&pool, &signal).await;
    close(&pool, &signal.dedup_key, at + Duration::seconds(1)).await;
    let due = at + Duration::seconds(2);

    let first = claim(&pool, due).await;
    let opened: Vec<_> = ours(&first, &signal).collect();
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].transition, Transition::Opened);
    let opened_id = opened[0].id;

    with_tx(&pool, map_err, async |tx| {
        PostgresSignalNotificationRepository::new(&tx)
            .reschedule(
                opened_id,
                1,
                due + Duration::minutes(1),
                "the endpoint answered 500",
            )
            .await
    })
    .await
    .expect("rescheduled");
    let while_failing = claim(&pool, due + Duration::minutes(3)).await;
    let after_failure: Vec<_> = ours(&while_failing, &signal)
        .map(|n| n.transition)
        .collect();

    mark_sent(&pool, opened_id, due).await;
    let after_open = claim(&pool, due + Duration::minutes(6)).await;
    let closes: Vec<_> = ours(&after_open, &signal).map(|n| n.transition).collect();
    forget(&pool, &[&signal]).await;

    assert_eq!(
        after_failure,
        [Transition::Opened],
        "only the open is retried, the close stays behind it"
    );
    assert_eq!(closes, [Transition::Closed]);
}

async fn mark_sent(pool: &PgPool, id: SignalNotificationId, at: DateTime<Utc>) {
    with_tx(pool, map_err, async |tx| {
        PostgresSignalNotificationRepository::new(&tx)
            .mark_sent(id, at)
            .await
    })
    .await
    .expect("sent");
}

/// @spec-dhalert-8
#[tokio::test]
async fn an_hour_old_notification_expires_and_takes_its_close_with_it() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();
    let signal = unreachable_signal(at - Duration::minutes(61));
    write(&pool, &signal).await;
    close(&pool, &signal.dedup_key, at - Duration::minutes(1)).await;

    expire(&pool, at - Duration::hours(1)).await;
    let claimed = claim(&pool, at).await;

    let events = events(&pool, &signal).await;
    forget(&pool, &[&signal]).await;

    assert_eq!(ours(&claimed, &signal).count(), 0);
    assert_eq!(
        events,
        [
            ("opened".to_string(), "expired".to_string()),
            ("closed".to_string(), "expired".to_string()),
        ]
    );
}

/// @spec-dhalert-10
#[tokio::test]
async fn a_signal_open_before_notifications_existed_is_never_posted() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();
    let signal = unreachable_signal(at);
    sqlx::query(
        "INSERT INTO signals (id, kind, subject_kind, subject_deployment_id, dedup_key, message, opened_at, last_seen_at)
         VALUES ($1, 'deployment.unreachable', 'deployment', $2, $3, $4, $5, $5)",
    )
    .bind(signal.id.0)
    .bind(Uuid::new_v4())
    .bind(&signal.dedup_key)
    .bind(&signal.message)
    .bind(at)
    .execute(&pool)
    .await
    .expect("a signal from before the migration");

    close(&pool, &signal.dedup_key, at + Duration::seconds(1)).await;
    expire(&pool, at - Duration::hours(1)).await;
    let claimed = claim(&pool, at + Duration::seconds(2)).await;

    let events = events(&pool, &signal).await;
    forget(&pool, &[&signal]).await;

    assert_eq!(ours(&claimed, &signal).count(), 0);
    assert_eq!(events, [("closed".to_string(), "expired".to_string())]);
}
