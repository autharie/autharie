use chrono::{DateTime, Utc};

use autharie_domain::{
    CoreError,
    dataplane::value_objects::DataPlaneId,
    deployments::{
        DeploymentId,
        instance_health::{InstanceHealth, InstanceHealthReport, InstanceHealthRepository},
    },
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = InstanceHealth, backend = Postgres)]
pub struct PostgresInstanceHealthRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresInstanceHealthRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl InstanceHealthRepository for PostgresInstanceHealthRepository<'_> {
    async fn record_for_dataplane(
        &self,
        dataplane_id: DataPlaneId,
        reports: &[InstanceHealthReport],
        reported_at: DateTime<Utc>,
    ) -> Result<u64, CoreError> {
        // ON CONFLICT refuses to touch one row twice in a statement.
        let mut latest: Vec<&InstanceHealthReport> = Vec::with_capacity(reports.len());
        for report in reports {
            match latest
                .iter_mut()
                .find(|kept| kept.deployment_id == report.deployment_id)
            {
                Some(kept) => *kept = report,
                None => latest.push(report),
            }
        }
        let ids: Vec<uuid::Uuid> = latest.iter().map(|r| r.deployment_id.0).collect();
        let ready: Vec<bool> = latest.iter().map(|r| r.ready).collect();

        let result = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                INSERT INTO deployment_instance_health (deployment_id, ready, reported_at)
                SELECT reported.deployment_id, reported.ready, $4
                FROM UNNEST($1::uuid[], $2::bool[]) AS reported(deployment_id, ready)
                JOIN deployments ON deployments.id = reported.deployment_id
                WHERE deployments.dataplane_id = $3
                ON CONFLICT (deployment_id) DO UPDATE
                SET ready = EXCLUDED.ready, reported_at = EXCLUDED.reported_at
                "#,
                &ids,
                &ready,
                dataplane_id.0,
                reported_at,
            )
            .execute(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to record instance health: {e}"),
        })?;

        Ok(result.rows_affected())
    }

    async fn list_all(&self) -> Result<Vec<InstanceHealth>, CoreError> {
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"SELECT deployment_id, ready, reported_at FROM deployment_instance_health"#
            )
            .fetch_all(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to list instance health: {e}"),
        })?;

        Ok(rows
            .into_iter()
            .map(|row| InstanceHealth {
                deployment_id: DeploymentId(row.deployment_id),
                ready: row.ready,
                reported_at: row.reported_at,
            })
            .collect())
    }
}
