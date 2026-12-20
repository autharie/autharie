use chrono::{DateTime, Utc};

use autharie_domain::{
    CoreError,
    signals::{
        SignalKind,
        notification::{SignalNotification, SignalNotificationId, Transition},
        ports::SignalNotificationRepository,
    },
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

fn database_error(action: &'static str) -> impl Fn(sqlx::Error) -> CoreError {
    move |e| CoreError::DatabaseError {
        message: format!("Failed to {action}: {e}"),
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = SignalNotification, backend = Postgres)]
pub struct PostgresSignalNotificationRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresSignalNotificationRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl SignalNotificationRepository for PostgresSignalNotificationRepository<'_> {
    async fn expire_older_than(&self, cutoff: DateTime<Utc>) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;

        sqlx::query!(
            r#"
            UPDATE signal_notifications
            SET state = 'expired'
            WHERE state = 'pending' AND created_at < $1
            "#,
            cutoff,
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("expire old signal notifications"))?;

        // A separate statement, so that it sees the opens the first one just
        // expired.
        sqlx::query!(
            r#"
            UPDATE signal_notifications n
            SET state = 'expired'
            WHERE n.state = 'pending'
              AND n.transition = 'closed'
              AND NOT EXISTS (
                  SELECT 1 FROM signal_notifications o
                  WHERE o.signal_id = n.signal_id
                    AND o.transition = 'opened'
                    AND o.state IN ('pending', 'sent')
              )
            "#,
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("expire orphan signal closes"))?;

        Ok(())
    }

    async fn claim_due(
        &self,
        now: DateTime<Utc>,
        limit: usize,
        lease_until: DateTime<Utc>,
    ) -> Result<Vec<SignalNotification>, CoreError> {
        let mut rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                WITH due AS (
                    SELECT n.id
                    FROM signal_notifications n
                    WHERE n.state = 'pending'
                      AND n.next_attempt_at <= $1
                      AND NOT (
                          n.transition = 'closed'
                          AND EXISTS (
                              SELECT 1 FROM signal_notifications o
                              WHERE o.signal_id = n.signal_id
                                AND o.transition = 'opened'
                                AND o.state = 'pending'
                          )
                      )
                    ORDER BY n.created_at, n.id
                    LIMIT $2
                    FOR UPDATE OF n SKIP LOCKED
                )
                UPDATE signal_notifications
                SET next_attempt_at = $3
                FROM due, signals s
                WHERE signal_notifications.id = due.id
                  AND s.id = signal_notifications.signal_id
                RETURNING signal_notifications.id AS "id!",
                          signal_notifications.transition AS "transition!",
                          signal_notifications.attempts AS "attempts!",
                          signal_notifications.created_at AS "created_at!",
                          s.kind AS "kind!",
                          s.message AS "message!",
                          s.opened_at AS "opened_at!",
                          s.closed_at
                "#,
                now,
                i64::try_from(limit).unwrap_or(i64::MAX),
                lease_until,
            )
            .fetch_all(&mut ***tx)
            .await
            .map_err(database_error("claim the signal notifications"))?
        };

        rows.sort_by_key(|row| (row.created_at, row.id));

        rows.into_iter()
            .map(|row| {
                Ok(SignalNotification {
                    id: SignalNotificationId(row.id),
                    transition: row.transition.parse::<Transition>()?,
                    attempts: row.attempts,
                    kind: row.kind.parse::<SignalKind>()?,
                    message: row.message,
                    opened_at: row.opened_at,
                    closed_at: row.closed_at,
                })
            })
            .collect()
    }

    async fn mark_sent(
        &self,
        id: SignalNotificationId,
        at: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            r#"
            UPDATE signal_notifications
            SET state = 'sent', sent_at = $2, last_error = NULL
            WHERE id = $1
            "#,
            id.0,
            at,
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("mark the signal notification sent"))?;

        Ok(())
    }

    async fn reschedule(
        &self,
        id: SignalNotificationId,
        attempts: i32,
        next_attempt_at: DateTime<Utc>,
        error: &str,
    ) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            r#"
            UPDATE signal_notifications
            SET attempts = $2, next_attempt_at = $3, last_error = $4
            WHERE id = $1 AND state = 'pending'
            "#,
            id.0,
            attempts,
            next_attempt_at,
            error,
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("reschedule the signal notification"))?;

        Ok(())
    }
}
