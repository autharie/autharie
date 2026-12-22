use std::collections::HashMap;

use chrono::{DateTime, NaiveDate, Utc};

use autharie_domain::{
    CoreError,
    deployments::{
        DeploymentId,
        reachability_history::{
            DailyCheckCount, FirstChecks, MAX_GAP, ReachabilityCheck, ReachabilityCheckRepository,
        },
    },
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = ReachabilityCheck, backend = Postgres)]
pub struct PostgresReachabilityChecksRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresReachabilityChecksRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl ReachabilityCheckRepository for PostgresReachabilityChecksRepository<'_> {
    async fn record_check(&self, check: ReachabilityCheck) -> Result<(), CoreError> {
        {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                INSERT INTO deployment_reachability_checks (
                    deployment_id,
                    checked_at,
                    reachable
                )
                VALUES ($1, $2, $3)
                "#,
                check.deployment_id.0,
                check.checked_at,
                check.reachable,
            )
            .execute(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to record reachability check: {e}"),
        })?;

        Ok(())
    }

    async fn get_checks_since(
        &self,
        deployment_id: DeploymentId,
        since: DateTime<Utc>,
    ) -> Result<Vec<ReachabilityCheck>, CoreError> {
        let mut tx = self.tx.lock().await;

        let rows: Vec<(DateTime<Utc>, bool)> = sqlx::query_as(
            r#"
            SELECT checked_at, reachable
            FROM deployment_reachability_checks
            WHERE deployment_id = $1
              AND checked_at >= $2
            ORDER BY checked_at ASC, id ASC
            "#,
        )
        .bind(deployment_id.0)
        .bind(since)
        .fetch_all(&mut ***tx)
        .await
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to query checks since {since}: {e}"),
        })?;

        Ok(rows
            .into_iter()
            .map(|(checked_at, reachable)| ReachabilityCheck {
                deployment_id,
                checked_at,
                reachable,
            })
            .collect())
    }

    async fn daily_check_counts(
        &self,
        deployment_id: DeploymentId,
        since: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<Vec<DailyCheckCount>, CoreError> {
        let mut tx = self.tx.lock().await;

        // Days are UTC calendar days whatever the session time zone is, so
        // the console and the database agree on where a day starts.
        let rows: Vec<(NaiveDate, i64, i64, i64)> = sqlx::query_as(
            r#"
            SELECT (checked_at AT TIME ZONE 'UTC')::date AS day,
                   COUNT(*) AS checks,
                   COUNT(*) FILTER (WHERE NOT reachable) AS failed,
                   ROUND(COALESCE(
                     SUM(EXTRACT(EPOCH FROM lasted))
                       FILTER (WHERE NOT reachable AND EXTRACT(EPOCH FROM lasted) BETWEEN 0 AND $4),
                     0))::bigint AS down_seconds
            FROM (SELECT checked_at,
                         reachable,
                         LEAD(checked_at, 1, $3) OVER (ORDER BY checked_at, id) - checked_at
                           AS lasted
                    FROM deployment_reachability_checks
                   WHERE deployment_id = $1
                     AND checked_at >= $2) checks
            GROUP BY 1
            ORDER BY 1 ASC
            "#,
        )
        .bind(deployment_id.0)
        .bind(since)
        .bind(now)
        .bind(MAX_GAP.num_seconds())
        .fetch_all(&mut ***tx)
        .await
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to count checks per day since {since}: {e}"),
        })?;

        Ok(rows
            .into_iter()
            .map(|(day, checks, failed, down_seconds)| DailyCheckCount {
                day,
                checks,
                failed,
                down_seconds,
            })
            .collect())
    }

    async fn first_checks(&self, deployment_id: DeploymentId) -> Result<FirstChecks, CoreError> {
        let mut tx = self.tx.lock().await;

        let (first_checked_at, first_reachable_at): (Option<DateTime<Utc>>, Option<DateTime<Utc>>) =
            sqlx::query_as(
                r#"
                SELECT MIN(checked_at),
                       MIN(checked_at) FILTER (WHERE reachable)
                FROM deployment_reachability_checks
                WHERE deployment_id = $1
                "#,
            )
            .bind(deployment_id.0)
            .fetch_one(&mut ***tx)
            .await
            .map_err(|e| CoreError::DatabaseError {
                message: format!("Failed to read the first checks: {e}"),
            })?;

        Ok(FirstChecks {
            first_checked_at,
            first_reachable_at,
        })
    }

    async fn unreachable_since(
        &self,
        deployment_ids: &[DeploymentId],
        observed_after: DateTime<Utc>,
    ) -> Result<HashMap<DeploymentId, DateTime<Utc>>, CoreError> {
        let ids: Vec<uuid::Uuid> = deployment_ids.iter().map(|id| id.0).collect();
        let mut tx = self.tx.lock().await;

        let rows: Vec<(uuid::Uuid, DateTime<Utc>)> = sqlx::query_as(
            r#"
            SELECT d.id,
                   COALESCE(
                     (SELECT MIN(f.checked_at)
                        FROM deployment_reachability_checks f
                       WHERE f.deployment_id = d.id
                         AND NOT f.reachable
                         AND f.checked_at > COALESCE(
                               (SELECT MAX(g.checked_at)
                                  FROM deployment_reachability_checks g
                                 WHERE g.deployment_id = d.id AND g.reachable),
                               '-infinity'::timestamptz)),
                     last.checked_at) AS since
              FROM unnest($1::uuid[]) AS d(id)
              JOIN LATERAL (
                    SELECT l.checked_at, l.reachable
                      FROM deployment_reachability_checks l
                     WHERE l.deployment_id = d.id
                     ORDER BY l.checked_at DESC, l.id DESC
                     LIMIT 1) last ON true
             WHERE NOT last.reachable AND last.checked_at >= $2
            "#,
        )
        .bind(&ids)
        .bind(observed_after)
        .fetch_all(&mut ***tx)
        .await
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to resolve unreachable deployments: {e}"),
        })?;

        Ok(rows
            .into_iter()
            .map(|(id, since)| (DeploymentId(id), since))
            .collect())
    }

    async fn purge_old_checks(&self, retention: chrono::Duration) -> Result<u64, CoreError> {
        let cutoff = Utc::now() - retention;

        let result = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                DELETE FROM deployment_reachability_checks
                WHERE checked_at < $1
                "#,
                cutoff,
            )
            .execute(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to purge old checks: {e}"),
        })?;

        Ok(result.rows_affected())
    }
}
