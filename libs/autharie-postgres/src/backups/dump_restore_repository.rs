use chrono::{DateTime, Utc};
use sqlx::FromRow;
use std::str::FromStr;
use uuid::Uuid;

use autharie_domain::{
    CoreError,
    backups::dumps::{DumpName, DumpRestore, DumpRestoreRepository, DumpRestoreStatus},
    deployments::DeploymentId,
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

const ONE_IN_FLIGHT: &str = "dump_restores_one_in_flight";

#[derive(FromRow)]
struct DumpRestoreRow {
    id: Uuid,
    dump: String,
    status: String,
    reason: Option<String>,
    requested_at: DateTime<Utc>,
    finished_at: Option<DateTime<Utc>>,
}

impl DumpRestoreRow {
    fn into_restore(self) -> Result<DumpRestore, CoreError> {
        Ok(DumpRestore {
            id: self.id,
            dump: DumpName::new(&self.dump)?,
            status: DumpRestoreStatus::from_str(self.status.as_str())?,
            requested_at: self.requested_at,
            finished_at: self.finished_at,
            reason: self.reason,
        })
    }
}

fn database_error(error: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: error.to_string(),
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = DumpRestore, backend = Postgres)]
pub struct PostgresDumpRestoreRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresDumpRestoreRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl DumpRestoreRepository for PostgresDumpRestoreRepository<'_> {
    async fn request(
        &self,
        id: Uuid,
        deployment: &DeploymentId,
        dump: &DumpName,
        requested_by: Option<Uuid>,
        at: DateTime<Utc>,
    ) -> Result<DumpRestore, CoreError> {
        let mut tx = self.tx.lock().await;

        let row = sqlx::query_as!(
            DumpRestoreRow,
            r#"
            INSERT INTO dump_restores (id, deployment_id, dump, status, requested_by, requested_at)
            VALUES ($1, $2, $3, 'requested', $4, $5)
            RETURNING id, dump, status, reason, requested_at, finished_at
            "#,
            id,
            deployment.0,
            dump.as_str(),
            requested_by,
            at,
        )
        .fetch_one(&mut ***tx)
        .await
        .map_err(|error| match error.as_database_error() {
            Some(database) if database.constraint() == Some(ONE_IN_FLIGHT) => {
                CoreError::DumpRestoreInFlight {
                    deployment: deployment.0,
                }
            }
            _ => database_error(error),
        })?;

        row.into_restore()
    }

    async fn latest(&self, deployment: &DeploymentId) -> Result<Option<DumpRestore>, CoreError> {
        let mut tx = self.tx.lock().await;

        sqlx::query_as!(
            DumpRestoreRow,
            r#"
            SELECT id, dump, status, reason, requested_at, finished_at
            FROM dump_restores
            WHERE deployment_id = $1
            ORDER BY requested_at DESC
            LIMIT 1
            "#,
            deployment.0,
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(database_error)?
        .map(DumpRestoreRow::into_restore)
        .transpose()
    }

    async fn settle(
        &self,
        id: Uuid,
        deployment: &DeploymentId,
        status: DumpRestoreStatus,
        reason: Option<&str>,
        at: DateTime<Utc>,
    ) -> Result<Option<DumpRestore>, CoreError> {
        let mut tx = self.tx.lock().await;

        sqlx::query_as!(
            DumpRestoreRow,
            r#"
            UPDATE dump_restores
            SET status = $3, reason = $4, finished_at = $5
            WHERE id = $1 AND deployment_id = $2 AND status = 'requested'
            RETURNING id, dump, status, reason, requested_at, finished_at
            "#,
            id,
            deployment.0,
            status.as_str(),
            reason,
            at,
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(database_error)?
        .map(DumpRestoreRow::into_restore)
        .transpose()
    }

    async fn fail_overdue(&self, before: DateTime<Utc>, reason: &str) -> Result<u64, CoreError> {
        let mut tx = self.tx.lock().await;

        let failed = sqlx::query!(
            r#"
            UPDATE dump_restores
            SET status = 'failed', reason = $2, finished_at = now()
            WHERE status = 'requested' AND requested_at < $1
            "#,
            before,
            reason,
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error)?;

        Ok(failed.rows_affected())
    }
}
