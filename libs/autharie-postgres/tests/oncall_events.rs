use autharie_domain::{
    CoreError,
    oncall::{
        events::OncallEventKind,
        feed::{ConsumerName, OncallEventRepository},
    },
    signals::{
        Signal, SignalId, SignalKind, SignalSubject,
        ports::{SignalRepository, SignalWrite},
    },
};
use autharie_persistence::with_tx;
use autharie_postgres::{
    incidents::PostgresIncidentRepository, oncall::PostgresOncallEventRepository,
    signals::PostgresSignalRepository,
};
use chrono::{DateTime, Duration, SubsecRound, Utc};
use serde_json::json;
use sqlx::PgPool;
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

fn consumer() -> ConsumerName {
    ConsumerName::new(&format!("test-{}", Uuid::new_v4())).expect("valid name")
}

async fn reset(pool: &PgPool) {
    sqlx::query("DELETE FROM oncall_event_cursors")
        .execute(pool)
        .await
        .expect("cursors cleared");
    sqlx::query("DELETE FROM oncall_events")
        .execute(pool)
        .await
        .expect("events cleared");
}

async fn append(pool: &PgPool, kind: OncallEventKind, at: DateTime<Utc>) -> i64 {
    with_tx(pool, map_err, async |tx| {
        PostgresOncallEventRepository::new(&tx)
            .append(kind, json!({}), at)
            .await
    })
    .await
    .expect("appended")
    .sequence
}

async fn confirm(pool: &PgPool, who: &ConsumerName, sequence: i64) -> i64 {
    with_tx(pool, map_err, async |tx| {
        PostgresOncallEventRepository::new(&tx)
            .confirm(who, sequence, now())
            .await
    })
    .await
    .expect("confirmed")
}

async fn kinds(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar("SELECT kind FROM oncall_events ORDER BY sequence")
        .fetch_all(pool)
        .await
        .expect("kinds")
}

fn signal(key: &str) -> Signal {
    Signal::open(
        SignalId(Uuid::new_v4()),
        SignalKind::ActionStuck,
        SignalSubject::Action { id: Uuid::new_v4() },
        key.to_string(),
        "stuck".to_string(),
        now(),
    )
}

#[tokio::test]
async fn events_are_listed_in_append_order_after_a_sequence() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = SERIAL.lock().await;
    reset(&pool).await;

    let first = append(&pool, OncallEventKind::SignalOpened, now()).await;
    let second = append(&pool, OncallEventKind::SignalClosed, now()).await;
    let third = append(&pool, OncallEventKind::SignalOpened, now()).await;

    let after_first = with_tx(&pool, map_err, async |tx| {
        PostgresOncallEventRepository::new(&tx)
            .list_after(first, 10)
            .await
    })
    .await
    .expect("listed");
    let limited = with_tx(&pool, map_err, async |tx| {
        PostgresOncallEventRepository::new(&tx)
            .list_after(0, 2)
            .await
    })
    .await
    .expect("listed");

    assert!(first < second && second < third);
    assert_eq!(
        after_first.iter().map(|e| e.sequence).collect::<Vec<_>>(),
        [second, third]
    );
    assert_eq!(after_first[0].kind, OncallEventKind::SignalClosed);
    assert_eq!(limited.len(), 2);
    reset(&pool).await;
}

#[tokio::test]
async fn a_confirmation_never_moves_backward() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = SERIAL.lock().await;
    let who = consumer();

    let unknown = with_tx(&pool, map_err, async |tx| {
        PostgresOncallEventRepository::new(&tx).cursor(&who).await
    })
    .await
    .expect("cursor");
    let high = confirm(&pool, &who, 10).await;
    let lower = confirm(&pool, &who, 4).await;
    let read = with_tx(&pool, map_err, async |tx| {
        PostgresOncallEventRepository::new(&tx).cursor(&who).await
    })
    .await
    .expect("cursor");

    sqlx::query("DELETE FROM oncall_event_cursors WHERE consumer = $1")
        .bind(who.as_str())
        .execute(&pool)
        .await
        .expect("cleanup");

    assert_eq!(unknown, 0);
    assert_eq!(high, 10);
    assert_eq!(lower, 10);
    assert_eq!(read, 10);
}

#[tokio::test]
async fn purge_keeps_what_nobody_confirmed() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = SERIAL.lock().await;
    reset(&pool).await;
    let old = now() - Duration::days(40);

    let first = append(&pool, OncallEventKind::SignalOpened, old).await;
    let second = append(&pool, OncallEventKind::SignalClosed, old).await;
    let recent = append(&pool, OncallEventKind::SignalOpened, now()).await;
    let cutoff = now() - Duration::days(30);

    let purge = async || {
        with_tx(&pool, map_err, async |tx| {
            PostgresOncallEventRepository::new(&tx).purge(cutoff).await
        })
        .await
        .expect("purged")
    };

    let without_a_cursor = purge().await;
    let who = consumer();
    confirm(&pool, &who, first).await;
    let confirmed_first = purge().await;
    confirm(&pool, &who, recent).await;
    let confirmed_all = purge().await;
    let remaining: Vec<i64> = sqlx::query_scalar("SELECT sequence FROM oncall_events")
        .fetch_all(&pool)
        .await
        .expect("remaining");
    reset(&pool).await;

    assert_eq!(without_a_cursor, 0);
    assert_eq!(confirmed_first, 1);
    assert_eq!(
        confirmed_all, 1,
        "the second old one goes, the recent stays"
    );
    assert_eq!(remaining, [recent]);
    assert!(second > first);
}

#[tokio::test]
async fn a_refreshed_signal_writes_no_event_and_open_then_close_writes_two() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = SERIAL.lock().await;
    reset(&pool).await;
    let key = format!("oncall-{}", Uuid::new_v4());
    let first = signal(&key);
    let again = signal(&key);

    let (opened, refreshed, closed) = with_tx(&pool, map_err, async |tx| {
        let signals = PostgresSignalRepository::new(&tx);
        let opened = signals.write(first.clone()).await?;
        let refreshed = signals.write(again.clone()).await?;
        let closed = signals.close(&key, now()).await?;
        Ok((opened, refreshed, closed))
    })
    .await
    .expect("written");

    assert!(matches!(opened, SignalWrite::Opened(ref s) if s.id == first.id));
    assert_eq!(refreshed, SignalWrite::Refreshed);
    assert_eq!(closed.map(|s| s.id), Some(first.id));
    sqlx::query("DELETE FROM signal_notifications WHERE signal_id = $1")
        .bind(first.id.0)
        .execute(&pool)
        .await
        .expect("cleanup");
    sqlx::query("DELETE FROM signals WHERE dedup_key = $1")
        .bind(&key)
        .execute(&pool)
        .await
        .expect("cleanup");
}

#[tokio::test]
async fn the_application_writes_one_event_per_transition() {
    let Some(pool) = pool().await else {
        return;
    };
    let _serial = SERIAL.lock().await;
    reset(&pool).await;
    let key = format!("oncall-{}", Uuid::new_v4());
    let first = signal(&key);
    let id = first.id.0;

    with_tx(&pool, map_err, async |tx| {
        let signals = PostgresSignalRepository::new(&tx);
        let events = PostgresOncallEventRepository::new(&tx);
        let incidents = PostgresIncidentRepository::new(&tx);
        for signal in [first.clone(), signal(&key)] {
            let written = signals.write(signal).await?;
            autharie_domain::oncall::feed::announce_signal_write(&events, &incidents, written)
                .await?;
        }
        let closed = signals.close(&key, now()).await?;
        autharie_domain::oncall::feed::announce_signal_close(&events, closed, now()).await?;
        let nothing = signals.close(&key, now()).await?;
        autharie_domain::oncall::feed::announce_signal_close(&events, nothing, now()).await
    })
    .await
    .expect("written");

    let written = kinds(&pool).await;
    sqlx::query("DELETE FROM signal_notifications WHERE signal_id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .expect("cleanup");
    sqlx::query("DELETE FROM signals WHERE dedup_key = $1")
        .bind(&key)
        .execute(&pool)
        .await
        .expect("cleanup");
    reset(&pool).await;

    assert_eq!(written, ["signal.opened", "signal.closed"]);
}
