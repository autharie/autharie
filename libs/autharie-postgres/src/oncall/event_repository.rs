use chrono::{DateTime, Utc};
use sqlx::FromRow;
use uuid::Uuid;

use autharie_domain::{
    CoreError,
    oncall::{
        events::{OncallEvent, OncallEventId, OncallEventKind},
        feed::{ConsumerName, OncallEventRepository},
    },
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

const APPEND_LOCK: i64 = 0x0A11_CA11_0E7E_0001;

#[derive(FromRow)]
struct EventRow {
    id: Uuid,
    sequence: i64,
    kind: String,
    data: serde_json::Value,
    at: DateTime<Utc>,
}

impl EventRow {
    fn into_event(self) -> Result<OncallEvent, CoreError> {
        Ok(OncallEvent {
            id: OncallEventId(self.id),
            sequence: self.sequence,
            kind: self.kind.parse::<OncallEventKind>()?,
            at: self.at,
            data: self.data,
        })
    }
}

fn failed(what: &str, e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: format!("Failed to {what}: {e}"),
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = OncallEvent, backend = Postgres)]
pub struct PostgresOncallEventRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresOncallEventRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl OncallEventRepository for PostgresOncallEventRepository<'_> {
    async fn append(
        &self,
        kind: OncallEventKind,
        data: serde_json::Value,
        at: DateTime<Utc>,
    ) -> Result<OncallEvent, CoreError> {
        let mut tx = self.tx.lock().await;

        sqlx::query!("SELECT pg_advisory_xact_lock($1)", APPEND_LOCK)
            .execute(&mut ***tx)
            .await
            .map_err(|e| failed("lock the on-call feed", e))?;

        let row = sqlx::query_as!(
            EventRow,
            r#"
            INSERT INTO oncall_events (id, kind, data, at)
            VALUES ($1, $2, $3, $4)
            RETURNING id AS "id!", sequence AS "sequence!", kind AS "kind!",
                      data AS "data!", at AS "at!"
            "#,
            Uuid::new_v4(),
            kind.as_str(),
            data,
            at,
        )
        .fetch_one(&mut ***tx)
        .await
        .map_err(|e| failed("append an on-call event", e))?;

        row.into_event()
    }

    async fn list_after(&self, after: i64, limit: usize) -> Result<Vec<OncallEvent>, CoreError> {
        let mut tx = self.tx.lock().await;

        let rows = sqlx::query_as!(
            EventRow,
            r#"
            SELECT id, sequence AS "sequence!", kind, data, at
            FROM oncall_events
            WHERE sequence > $1
            ORDER BY sequence
            LIMIT $2
            "#,
            after,
            limit as i64,
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(|e| failed("list on-call events", e))?;

        rows.into_iter().map(EventRow::into_event).collect()
    }

    async fn cursor(&self, consumer: &ConsumerName) -> Result<i64, CoreError> {
        let mut tx = self.tx.lock().await;

        let stored = sqlx::query_scalar!(
            "SELECT sequence FROM oncall_event_cursors WHERE consumer = $1",
            consumer.as_str(),
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(|e| failed("read an on-call cursor", e))?;

        Ok(stored.unwrap_or(0))
    }

    async fn confirm(
        &self,
        consumer: &ConsumerName,
        sequence: i64,
        at: DateTime<Utc>,
    ) -> Result<i64, CoreError> {
        let mut tx = self.tx.lock().await;

        sqlx::query_scalar!(
            r#"
            INSERT INTO oncall_event_cursors (consumer, sequence, updated_at)
            VALUES ($1, $2, $3)
            ON CONFLICT (consumer) DO UPDATE SET
                sequence = GREATEST(oncall_event_cursors.sequence, EXCLUDED.sequence),
                updated_at = EXCLUDED.updated_at
            RETURNING sequence AS "sequence!"
            "#,
            consumer.as_str(),
            sequence,
            at,
        )
        .fetch_one(&mut ***tx)
        .await
        .map_err(|e| failed("confirm an on-call cursor", e))
    }

    async fn purge(&self, confirmed_before: DateTime<Utc>) -> Result<u64, CoreError> {
        let mut tx = self.tx.lock().await;

        sqlx::query!(
            r#"
            DELETE FROM oncall_events
            WHERE at < $1
              AND sequence <= (SELECT COALESCE(MIN(sequence), 0) FROM oncall_event_cursors)
            "#,
            confirmed_before,
        )
        .execute(&mut ***tx)
        .await
        .map(|done| done.rows_affected())
        .map_err(|e| failed("purge on-call events", e))
    }
}
