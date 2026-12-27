use autharie_domain::{
    CoreError,
    incidents::IncidentId,
    oncall::{
        links::OperatorSubject,
        paging::{AnnouncedShift, Page, PageId, PageLevel, PageReason, ports::PageRepository},
    },
    signals::SignalId,
};
use autharie_persistence::with_tx;
use autharie_postgres::oncall::PostgresOncallPageRepository;
use chrono::{DateTime, Duration, SubsecRound, Utc};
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

async fn reset(pool: &PgPool) {
    for table in ["oncall_pages", "oncall_handover"] {
        sqlx::query(&format!("DELETE FROM {table}"))
            .execute(pool)
            .await
            .expect("table cleared");
    }
    sqlx::query("DELETE FROM incident_signals")
        .execute(pool)
        .await
        .expect("incident signals cleared");
    sqlx::query("DELETE FROM incidents")
        .execute(pool)
        .await
        .expect("incidents cleared");
    sqlx::query("DELETE FROM signals")
        .execute(pool)
        .await
        .expect("signals cleared");
}

async fn insert_incident(pool: &PgPool, severity: &str, opened_at: DateTime<Utc>) -> IncidentId {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO incidents (id, title, severity, state, opened_at) \
         VALUES ($1, 'Panne', $2, 'open', $3)",
    )
    .bind(id)
    .bind(severity)
    .bind(opened_at)
    .execute(pool)
    .await
    .expect("an incident");
    IncidentId(id)
}

async fn insert_signal(pool: &PgPool, opened_at: DateTime<Utc>) -> SignalId {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO signals (id, kind, subject_kind, subject_dataplane_id, dedup_key, message, \
         opened_at, last_seen_at) \
         VALUES ($1, 'deployment.unreachable', 'dataplane', $2, $3, 'down', $4, $4)",
    )
    .bind(id)
    .bind(Uuid::new_v4())
    .bind(id.to_string())
    .bind(opened_at)
    .execute(pool)
    .await
    .expect("a signal");
    SignalId(id)
}

fn page_for(reason: PageReason, at: DateTime<Utc>) -> Page {
    Page::open(
        PageId(Uuid::new_v4()),
        reason,
        vec![subject("alice")],
        Some(at + Duration::minutes(5)),
        at,
    )
}

async fn insert(pool: &PgPool, page: Page) -> Result<bool, CoreError> {
    with_tx(pool, map_err, async |tx| {
        PostgresOncallPageRepository::new(&tx).insert(&page).await
    })
    .await
}

#[tokio::test]
async fn a_reason_has_one_page() {
    let _serial = SERIAL.lock().await;
    let Some(pool) = pool().await else {
        return;
    };
    reset(&pool).await;
    let incident = insert_incident(&pool, "sev1", now()).await;
    let reason = PageReason::Incident(incident);

    assert!(insert(&pool, page_for(reason, now())).await.unwrap());
    assert!(!insert(&pool, page_for(reason, now())).await.unwrap());

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM oncall_pages")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn a_page_names_exactly_one_reason() {
    let _serial = SERIAL.lock().await;
    let Some(pool) = pool().await else {
        return;
    };
    reset(&pool).await;
    let incident = insert_incident(&pool, "sev1", now()).await;
    let signal = insert_signal(&pool, now()).await;

    for (incident_id, signal_id) in [(None, None), (Some(incident.0), Some(signal.0))] {
        let refused = sqlx::query(
            "INSERT INTO oncall_pages (id, incident_id, signal_id, level, targets, created_at) \
             VALUES ($1, $2, $3, 1, ARRAY['alice'], now())",
        )
        .bind(Uuid::new_v4())
        .bind(incident_id)
        .bind(signal_id)
        .execute(&pool)
        .await;
        assert!(refused.is_err());
    }
}

#[tokio::test]
async fn a_level_is_one_to_three() {
    let _serial = SERIAL.lock().await;
    let Some(pool) = pool().await else {
        return;
    };
    reset(&pool).await;
    let incident = insert_incident(&pool, "sev1", now()).await;

    for level in [0_i16, 4] {
        let refused = sqlx::query(
            "INSERT INTO oncall_pages (id, incident_id, level, targets, created_at) \
             VALUES ($1, $2, $3, ARRAY['alice'], now())",
        )
        .bind(Uuid::new_v4())
        .bind(incident.0)
        .bind(level)
        .execute(&pool)
        .await;
        assert!(refused.is_err(), "level {level}");
    }
}

#[tokio::test]
async fn an_acknowledger_needs_an_acknowledgement_and_stops_the_escalation() {
    let _serial = SERIAL.lock().await;
    let Some(pool) = pool().await else {
        return;
    };
    reset(&pool).await;
    let incident = insert_incident(&pool, "sev1", now()).await;

    let by_nobody = sqlx::query(
        "INSERT INTO oncall_pages (id, incident_id, level, targets, created_at, acknowledged_by) \
         VALUES ($1, $2, 1, ARRAY['alice'], now(), 'alice')",
    )
    .bind(Uuid::new_v4())
    .bind(incident.0)
    .execute(&pool)
    .await;
    assert!(by_nobody.is_err());

    let still_escalating = sqlx::query(
        "INSERT INTO oncall_pages (id, incident_id, level, targets, created_at, escalate_at, \
         acknowledged_at, acknowledged_by) \
         VALUES ($1, $2, 1, ARRAY['alice'], now(), now(), now(), 'alice')",
    )
    .bind(Uuid::new_v4())
    .bind(incident.0)
    .execute(&pool)
    .await;
    assert!(still_escalating.is_err());
}

#[tokio::test]
async fn the_last_level_does_not_escalate() {
    let _serial = SERIAL.lock().await;
    let Some(pool) = pool().await else {
        return;
    };
    reset(&pool).await;
    let incident = insert_incident(&pool, "sev1", now()).await;

    let refused = sqlx::query(
        "INSERT INTO oncall_pages (id, incident_id, level, targets, created_at, escalate_at) \
         VALUES ($1, $2, 3, ARRAY['alice', 'bob'], now(), now())",
    )
    .bind(Uuid::new_v4())
    .bind(incident.0)
    .execute(&pool)
    .await;

    assert!(refused.is_err());
}

#[tokio::test]
async fn a_page_survives_a_round_trip_and_its_escalation() {
    let _serial = SERIAL.lock().await;
    let Some(pool) = pool().await else {
        return;
    };
    reset(&pool).await;
    let signal = insert_signal(&pool, now()).await;
    let mut page = page_for(PageReason::Signal(signal), now());
    insert(&pool, page.clone()).await.unwrap();

    page.level = PageLevel::WithSecondary;
    page.targets = vec![subject("alice"), subject("bob")];
    page.escalate_at = Some(now() + Duration::minutes(20));
    let saved = page.clone();
    let found = with_tx(&pool, map_err, async |tx| {
        let repository = PostgresOncallPageRepository::new(&tx);
        repository.save(&saved).await?;
        repository.find_for_update(saved.id).await
    })
    .await
    .unwrap();

    assert_eq!(found, Some(page));
}

#[tokio::test]
async fn unpaged_lists_what_waits_and_ignores_what_was_paged_or_attached() {
    let _serial = SERIAL.lock().await;
    let Some(pool) = pool().await else {
        return;
    };
    reset(&pool).await;
    let at = now();
    let waiting = insert_incident(&pool, "sev1", at).await;
    let paged = insert_incident(&pool, "sev1", at).await;
    let old = insert_incident(&pool, "sev1", at - Duration::days(3)).await;
    let free = insert_signal(&pool, at).await;
    let attached = insert_signal(&pool, at).await;
    sqlx::query(
        "INSERT INTO incident_signals (incident_id, signal_id, attached_at) VALUES ($1, $2, now())",
    )
    .bind(waiting.0)
    .bind(attached.0)
    .execute(&pool)
    .await
    .unwrap();
    insert(&pool, page_for(PageReason::Incident(paged), at))
        .await
        .unwrap();

    let unpaged = with_tx(&pool, map_err, async |tx| {
        PostgresOncallPageRepository::new(&tx)
            .unpaged(at - Duration::hours(24), 50)
            .await
    })
    .await
    .unwrap();

    assert_eq!(unpaged.incidents, vec![waiting]);
    assert_eq!(unpaged.signals, vec![free]);
    assert!(!unpaged.incidents.contains(&old));
}

#[tokio::test]
async fn due_and_settled_pages_are_found() {
    let _serial = SERIAL.lock().await;
    let Some(pool) = pool().await else {
        return;
    };
    reset(&pool).await;
    let at = now();
    let due = insert_signal(&pool, at).await;
    let closed = insert_signal(&pool, at).await;
    sqlx::query("UPDATE signals SET closed_at = now() WHERE id = $1")
        .bind(closed.0)
        .execute(&pool)
        .await
        .unwrap();
    let first = page_for(PageReason::Signal(due), at - Duration::minutes(20));
    let second = page_for(PageReason::Signal(closed), at);
    insert(&pool, first.clone()).await.unwrap();
    insert(&pool, second.clone()).await.unwrap();

    let (found_due, found_settled) = with_tx(&pool, map_err, async |tx| {
        let repository = PostgresOncallPageRepository::new(&tx);
        Ok((repository.due(at, 50).await?, repository.settled(50).await?))
    })
    .await
    .unwrap();

    assert_eq!(found_due, vec![first.id]);
    assert_eq!(found_settled, vec![second.id]);
}

#[tokio::test]
async fn quiet_sev3_incidents_are_the_unpaged_ones_of_the_window() {
    let _serial = SERIAL.lock().await;
    let Some(pool) = pool().await else {
        return;
    };
    reset(&pool).await;
    let at = now();
    let quiet = insert_incident(&pool, "sev3", at - Duration::hours(2)).await;
    let outside = insert_incident(&pool, "sev3", at - Duration::hours(20)).await;
    let serious = insert_incident(&pool, "sev1", at - Duration::hours(2)).await;

    let found = with_tx(&pool, map_err, async |tx| {
        PostgresOncallPageRepository::new(&tx)
            .quiet_sev3(at - Duration::hours(10), at, 50)
            .await
    })
    .await
    .unwrap();

    assert_eq!(found, vec![quiet]);
    assert!(!found.contains(&outside) && !found.contains(&serious));
}

#[tokio::test]
async fn the_last_handover_is_a_singleton() {
    let _serial = SERIAL.lock().await;
    let Some(pool) = pool().await else {
        return;
    };
    reset(&pool).await;
    let at = now();
    let first = AnnouncedShift {
        shift_starts_at: at - Duration::days(7),
        primary: subject("alice"),
        secondary: Some(subject("bob")),
        shift_ends_at: at,
    };
    let second = AnnouncedShift {
        shift_starts_at: at,
        primary: subject("bob"),
        secondary: None,
        shift_ends_at: at + Duration::days(7),
    };

    let found = with_tx(&pool, map_err, async |tx| {
        let repository = PostgresOncallPageRepository::new(&tx);
        assert_eq!(repository.last_handover().await?, None);
        repository.save_handover(&first, at).await?;
        repository.save_handover(&second, at).await?;
        repository.last_handover().await
    })
    .await
    .unwrap();

    assert_eq!(found, Some(second));
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM oncall_handover")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);
}
