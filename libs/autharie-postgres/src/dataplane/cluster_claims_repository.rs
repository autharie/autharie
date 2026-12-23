use autharie_domain::{
    CoreError,
    audit::{
        AuditChange,
        fleet::{
            FleetActor, FleetAuditAction, FleetAuditEntry, FleetAuditEntryId, FleetTarget,
            ports::FleetAuditRepository,
        },
    },
    dataplane::{
        entities::DataPlane,
        ports::{DataPlaneRepository, Removal},
        shape::ClusterShape,
        value_objects::{Capacity, ClaimRenewal, DataPlaneAllocation, DataPlaneId},
    },
    deployments::ports::DeploymentRepository,
    generate_uuid_v7,
};
use autharie_macros::repository;
use autharie_persistence::SharedTx;
use chrono::{DateTime, Utc};
use serde_json::json;
use uuid::Uuid;

use crate::{
    audit::PostgresFleetAuditRepository, dataplane::PostgresDataPlaneRepository,
    deployments::PostgresDeploymentRepository,
};

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = ClusterClaims, backend = Postgres)]
pub struct PostgresClusterClaims<'tx> {
    tx: SharedTx<'tx>,
    worker: Option<Uuid>,
}

fn database_error(action: &'static str) -> impl FnOnce(sqlx::Error) -> CoreError {
    move |error| CoreError::DatabaseError {
        message: format!("Failed to {action}: {error}"),
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresClusterClaims<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self {
            tx: tx.clone(),
            worker: None,
        }
    }

    /// Claims made here carry `worker`, and what another worker claimed since
    /// is left alone.
    pub fn of_worker(tx: &SharedTx<'tx>, worker: Uuid) -> Self {
        Self {
            tx: tx.clone(),
            worker: Some(worker),
        }
    }

    async fn renewal(&self, id: &DataPlaneId, renewed: u64) -> Result<ClaimRenewal, CoreError> {
        if renewed > 0 {
            return Ok(ClaimRenewal::Held);
        }
        let mut tx = self.tx.lock().await;
        let taken_over = sqlx::query_scalar!(
            r#"
            SELECT claimed_by <> $2 AS "taken_over"
            FROM data_planes
            WHERE id = $1
            "#,
            id.0,
            self.worker
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(database_error("read who holds a claim"))?
        .flatten()
        .unwrap_or(false);

        Ok(if taken_over {
            ClaimRenewal::TakenOver
        } else {
            ClaimRenewal::Ended
        })
    }

    pub async fn claim_provisioning(
        &self,
        lease_seconds: f64,
        limit: i64,
    ) -> Result<Vec<DataPlaneId>, CoreError> {
        let mut tx = self.tx.lock().await;
        let claimed = sqlx::query_scalar!(
            r#"
            UPDATE data_planes
            SET provisioning_claimed_until = now() + make_interval(secs => $1),
                claimed_by = $3,
                updated_at = now()
            WHERE id IN (
                SELECT dp.id
                FROM data_planes dp
                LEFT JOIN deployments d ON d.id = dp.deployment_id
                WHERE dp.status = 'provisioning'
                  AND (
                        (dp.mode IN ('customer', 'exclusive')
                         AND d.id IS NOT NULL
                         AND d.deleted_at IS NULL)
                     OR (dp.mode = 'shared' AND dp.blueprint IS NOT NULL)
                  )
                  AND (
                        (dp.provisioning_claimed_until IS NOT NULL
                         AND dp.provisioning_claimed_until < now())
                     OR (dp.provisioning_claimed_until IS NULL
                         AND dp.herald_client_id IS NULL)
                  )
                ORDER BY dp.created_at
                LIMIT $2
                FOR UPDATE OF dp SKIP LOCKED
            )
            RETURNING id
            "#,
            lease_seconds,
            limit,
            self.worker
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(database_error("claim data planes to provision"))?;

        Ok(claimed.into_iter().map(DataPlaneId).collect())
    }

    pub async fn claim_reshapes(
        &self,
        lease_seconds: f64,
        limit: i64,
    ) -> Result<Vec<DataPlaneId>, CoreError> {
        let mut tx = self.tx.lock().await;
        let claimed = sqlx::query_scalar!(
            r#"
            UPDATE data_planes
            SET reshape_claimed_until = now() + make_interval(secs => $1),
                claimed_by = $3,
                reshape_failure = NULL,
                updated_at = now()
            WHERE id IN (
                SELECT dp.id
                FROM data_planes dp
                WHERE dp.pending_shape IS NOT NULL
                  AND dp.status IN ('active', 'draining')
                  AND (dp.reshape_claimed_until IS NULL
                       OR dp.reshape_claimed_until < now())
                ORDER BY dp.created_at
                LIMIT $2
                FOR UPDATE OF dp SKIP LOCKED
            )
            RETURNING id
            "#,
            lease_seconds,
            limit,
            self.worker
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(database_error("claim data planes to reshape"))?;

        Ok(claimed.into_iter().map(DataPlaneId).collect())
    }

    pub async fn complete_reshape(
        &self,
        id: &DataPlaneId,
        shape: &ClusterShape,
        capacity: &Capacity,
    ) -> Result<bool, CoreError> {
        let pending = serde_json::to_value(shape).map_err(|error| {
            CoreError::InternalError(format!("Failed to encode the shape: {error}"))
        })?;
        let mut tx = self.tx.lock().await;
        let affected = sqlx::query!(
            r#"
            UPDATE data_planes
            SET node_type = $2,
                min_nodes = $3,
                max_nodes = $4,
                volume_gib = $5,
                capacity_cpu_millis = $6,
                capacity_memory_mib = $7,
                capacity_storage_gib = $8,
                pending_shape = NULL,
                reshape_failure = NULL,
                reshape_claimed_until = NULL,
                updated_at = now()
            WHERE id = $1
              AND pending_shape = $9
              AND (claimed_by IS NULL OR claimed_by = $10)
            "#,
            id.0,
            shape.node_type,
            shape.min_nodes as i32,
            shape.max_nodes as i32,
            shape.volume_gib as i32,
            capacity.cpu_millis() as i32,
            capacity.memory_mib() as i32,
            capacity.storage_gib() as i32,
            pending,
            self.worker,
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("record a reshaped cluster"))?
        .rows_affected();

        Ok(affected > 0)
    }

    pub async fn defer_reshape(
        &self,
        id: &DataPlaneId,
        reason: &str,
        retry_after_seconds: f64,
    ) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;
        let affected = sqlx::query!(
            r#"
            UPDATE data_planes
            SET reshape_failure = $2,
                reshape_claimed_until = now() + make_interval(secs => $3),
                updated_at = now()
            WHERE id = $1
              AND pending_shape IS NOT NULL
              AND (claimed_by IS NULL OR claimed_by = $4)
            "#,
            id.0,
            reason,
            retry_after_seconds,
            self.worker
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("defer a reshape"))?
        .rows_affected();

        Ok(affected > 0)
    }

    pub async fn fail_reshape(&self, id: &DataPlaneId, reason: &str) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;
        let affected = sqlx::query!(
            r#"
            UPDATE data_planes
            SET pending_shape = NULL,
                reshape_failure = $2,
                reshape_claimed_until = NULL,
                updated_at = now()
            WHERE id = $1
              AND pending_shape IS NOT NULL
              AND (claimed_by IS NULL OR claimed_by = $3)
            "#,
            id.0,
            reason,
            self.worker
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("record a failed reshape"))?
        .rows_affected();

        Ok(affected > 0)
    }

    pub async fn renew_provisioning(
        &self,
        id: &DataPlaneId,
        lease_seconds: f64,
    ) -> Result<ClaimRenewal, CoreError> {
        let mut tx = self.tx.lock().await;
        let renewed = sqlx::query!(
            r#"
            UPDATE data_planes
            SET provisioning_claimed_until = now() + make_interval(secs => $2)
            WHERE id = $1
              AND status = 'provisioning'
              AND provisioning_claimed_until IS NOT NULL
              AND (claimed_by IS NULL OR claimed_by = $3)
            "#,
            id.0,
            lease_seconds,
            self.worker
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("renew a provisioning claim"))?
        .rows_affected();

        drop(tx);

        self.renewal(id, renewed).await
    }

    pub async fn renew_reshape(
        &self,
        id: &DataPlaneId,
        lease_seconds: f64,
    ) -> Result<ClaimRenewal, CoreError> {
        let mut tx = self.tx.lock().await;
        let renewed = sqlx::query!(
            r#"
            UPDATE data_planes
            SET reshape_claimed_until = now() + make_interval(secs => $2)
            WHERE id = $1
              AND pending_shape IS NOT NULL
              AND reshape_claimed_until IS NOT NULL
              AND (claimed_by IS NULL OR claimed_by = $3)
            "#,
            id.0,
            lease_seconds,
            self.worker
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("renew a reshape claim"))?
        .rows_affected();

        drop(tx);

        self.renewal(id, renewed).await
    }

    /// Deleted deployments whose data plane still holds unreleased provider
    /// resources `grace_seconds` after the deletion: `(data plane, deployment,
    /// provider, region, deleted at)`.
    pub async fn overdue_teardowns(
        &self,
        grace_seconds: f64,
    ) -> Result<Vec<(Uuid, Uuid, String, String, DateTime<Utc>)>, CoreError> {
        let mut tx = self.tx.lock().await;
        let rows = sqlx::query!(
            r#"
            SELECT dp.id AS "data_plane_id!",
                   d.id AS "deployment_id!",
                   dp.provider AS "provider!",
                   dp.region AS "region!",
                   d.deleted_at AS "deleted_at!"
            FROM data_planes dp
            JOIN deployments d ON d.id = dp.deployment_id
            WHERE dp.mode IN ('customer', 'exclusive')
              AND d.deleted_at IS NOT NULL
              AND d.deleted_at < now() - make_interval(secs => $1)
              AND EXISTS (
                  SELECT 1
                  FROM cluster_inventory ci
                  WHERE ci.data_plane_id = dp.id
                    AND ci.released_at IS NULL
              )
            ORDER BY d.deleted_at
            "#,
            grace_seconds
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(database_error("list the overdue teardowns"))?;

        Ok(rows
            .into_iter()
            .map(|row| {
                (
                    row.data_plane_id,
                    row.deployment_id,
                    row.provider,
                    row.region,
                    row.deleted_at,
                )
            })
            .collect())
    }

    pub async fn release_claim(&self, id: &DataPlaneId) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            r#"
            UPDATE data_planes
            SET provisioning_claimed_until = NULL,
                updated_at = now()
            WHERE id = $1
            "#,
            id.0
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("release a provisioning claim"))?;

        Ok(())
    }

    pub async fn complete_provisioning(&self, plane: &DataPlane) -> Result<bool, CoreError> {
        let Some(herald) = plane.herald.as_ref() else {
            return Err(CoreError::InternalError(format!(
                "data plane {} was completed without a herald binding",
                plane.id
            )));
        };

        let egress_address = plane.egress_address.map(|address| address.to_string());
        let mut tx = self.tx.lock().await;
        let affected = sqlx::query!(
            r#"
            UPDATE data_planes
            SET herald_client_id = $2,
                herald_subject = $3,
                capacity_cpu_millis = $4,
                capacity_memory_mib = $5,
                capacity_storage_gib = $6,
                capacity_max_deployments = $7,
                egress_address = $8,
                gateway_address = COALESCE($9, gateway_address),
                provisioning_claimed_until = NULL,
                updated_at = now()
            WHERE id = $1
              AND status IN ('provisioning', 'active')
              AND (claimed_by IS NULL OR claimed_by = $10)
            "#,
            plane.id.0,
            herald.client_id,
            herald.subject,
            plane.capacity.cpu_millis() as i32,
            plane.capacity.memory_mib() as i32,
            plane.capacity.storage_gib() as i32,
            plane.capacity.max_deployments().map(|n| n as i32),
            egress_address,
            plane.gateway_address,
            self.worker,
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("record a provisioned cluster"))?
        .rows_affected();

        Ok(affected > 0)
    }

    pub async fn fail_provisioning(
        &self,
        id: &DataPlaneId,
        reason: &str,
    ) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;
        let affected = sqlx::query!(
            r#"
            UPDATE data_planes
            SET status = 'failed',
                failure_reason = $2,
                provisioning_claimed_until = NULL,
                updated_at = now()
            WHERE id = $1
              AND status = 'provisioning'
              AND (claimed_by IS NULL OR claimed_by = $3)
            "#,
            id.0,
            reason,
            self.worker
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("mark a provisioning data plane failed"))?
        .rows_affected();

        Ok(affected > 0)
    }

    /// Fails the built planes that have not reported since their build ended.
    /// A heartbeat after that promotes the plane, so one still `provisioning`
    /// had none, even if `last_seen_at` holds one from the build itself.
    pub async fn fail_silent(
        &self,
        silent_for_seconds: f64,
        reason: &str,
    ) -> Result<Vec<DataPlaneId>, CoreError> {
        let mut tx = self.tx.lock().await;
        let failed = sqlx::query_scalar!(
            r#"
            UPDATE data_planes
            SET status = 'failed',
                failure_reason = $2,
                updated_at = now()
            WHERE (mode IN ('customer', 'exclusive')
                   OR (mode = 'shared' AND blueprint IS NOT NULL))
              AND status = 'provisioning'
              AND herald_client_id IS NOT NULL
              AND provisioning_claimed_until IS NULL
              AND updated_at < now() - make_interval(secs => $1)
            RETURNING id
            "#,
            silent_for_seconds,
            reason
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(database_error(
            "fail the data planes whose Herald never called in",
        ))?;

        Ok(failed.into_iter().map(DataPlaneId).collect())
    }

    pub async fn begin_teardown(&self, id: &DataPlaneId) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            "UPDATE data_planes SET teardown_attempted_at = now() WHERE id = $1",
            id.0
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("record a teardown attempt"))?;

        Ok(())
    }

    pub async fn teardown_candidates(
        &self,
        retry_after_seconds: f64,
        limit: i64,
    ) -> Result<Vec<DataPlaneId>, CoreError> {
        let mut tx = self.tx.lock().await;
        let ids = sqlx::query_scalar!(
            r#"
            SELECT dp.id AS "id!"
            FROM data_planes dp
            LEFT JOIN deployments d ON d.id = dp.deployment_id
            WHERE (dp.provisioning_claimed_until IS NULL
                   OR dp.provisioning_claimed_until < now())
              AND (
                    (dp.mode IN ('customer', 'exclusive')
                     AND (
                            ((d.id IS NULL OR d.deleted_at IS NOT NULL)
                             AND dp.status NOT IN ('disabled', 'failed'))
                         OR ((d.id IS NULL OR d.deleted_at IS NOT NULL OR dp.status = 'failed')
                             AND EXISTS (
                                 SELECT 1
                                 FROM cluster_inventory ci
                                 WHERE ci.data_plane_id = dp.id
                                   AND ci.released_at IS NULL
                             ))
                     ))
                 OR (dp.mode = 'shared'
                     AND dp.blueprint IS NOT NULL
                     AND (dp.status = 'failed'
                          OR (dp.status = 'disabled'
                              AND NOT EXISTS (
                                  SELECT 1
                                  FROM deployments hosted
                                  WHERE hosted.dataplane_id = dp.id
                                    AND hosted.deleted_at IS NULL
                              )))
                     AND EXISTS (
                         SELECT 1
                         FROM cluster_inventory ci
                         WHERE ci.data_plane_id = dp.id
                           AND ci.released_at IS NULL
                     ))
              )
              AND (dp.teardown_attempted_at IS NULL
                   OR dp.teardown_attempted_at <= now() - make_interval(secs => $1))
            ORDER BY dp.teardown_attempted_at NULLS FIRST, dp.created_at
            LIMIT $2
            "#,
            retry_after_seconds,
            limit
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(database_error("list data planes to tear down"))?;

        Ok(ids.into_iter().map(DataPlaneId).collect())
    }

    pub async fn removable(&self, limit: i64) -> Result<Vec<DataPlaneId>, CoreError> {
        let mut tx = self.tx.lock().await;
        let ids = sqlx::query_scalar!(
            r#"
            SELECT dp.id AS "id!"
            FROM data_planes dp
            LEFT JOIN deployments d ON d.id = dp.deployment_id
            WHERE dp.mode = 'exclusive'
              AND dp.status IN ('disabled', 'failed')
              AND d.id IS NULL
              AND (dp.provisioning_claimed_until IS NULL
                   OR dp.provisioning_claimed_until < now())
              AND NOT EXISTS (
                  SELECT 1
                  FROM cluster_inventory ci
                  WHERE ci.data_plane_id = dp.id
                    AND ci.released_at IS NULL
              )
            ORDER BY dp.created_at
            LIMIT $1
            "#,
            limit
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(database_error(
            "list released exclusive data planes of purged deployments",
        ))?;

        Ok(ids.into_iter().map(DataPlaneId).collect())
    }

    pub async fn remove_released(&self, id: &DataPlaneId) -> Result<bool, CoreError> {
        let data_planes = PostgresDataPlaneRepository::new(&self.tx);
        let Some(data_plane) = data_planes.find_by_id(id).await? else {
            return Ok(false);
        };
        let DataPlaneAllocation::Exclusive { deployment_id, .. } = data_plane.allocation else {
            return Ok(false);
        };
        if data_plane.ensure_removable().is_err() {
            return Ok(false);
        }
        if PostgresDeploymentRepository::new(&self.tx)
            .get_by_id(deployment_id)
            .await?
            .is_some()
        {
            return Ok(false);
        }

        match data_planes.remove(id).await? {
            Removal::InfrastructureRemains => Ok(false),
            Removal::Removed => {
                PostgresFleetAuditRepository::new(&self.tx)
                    .append(FleetAuditEntry::record(
                        FleetAuditEntryId(generate_uuid_v7()),
                        FleetActor::System,
                        FleetAuditAction::DataPlaneRemoved,
                        FleetTarget::DataPlane { id: *id },
                        Some(AuditChange::new(
                            json!({ "status": data_plane.status.to_string() }),
                            json!({ "status": "removed" }),
                        )?),
                        Utc::now(),
                    ))
                    .await?;
                Ok(true)
            }
        }
    }

    pub async fn disable(&self, id: &DataPlaneId) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;
        let affected = sqlx::query!(
            r#"
            UPDATE data_planes
            SET status = 'disabled',
                updated_at = now()
            WHERE id = $1
              AND status NOT IN ('failed', 'disabled')
            "#,
            id.0
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("disable a torn down data plane"))?
        .rows_affected();

        Ok(affected > 0)
    }

    pub async fn awaiting_deletion(&self, limit: i64) -> Result<Vec<DataPlaneId>, CoreError> {
        let mut tx = self.tx.lock().await;
        let ids = sqlx::query_scalar!(
            r#"
            SELECT dp.id AS "id!"
            FROM data_planes dp
            JOIN deployments d ON d.id = dp.deployment_id
            WHERE dp.mode IN ('customer', 'exclusive')
              AND dp.status IN ('disabled', 'failed')
              AND d.status = 'deleting'
              AND d.deleted_at IS NOT NULL
              AND (dp.provisioning_claimed_until IS NULL
                   OR dp.provisioning_claimed_until < now())
              AND NOT EXISTS (
                  SELECT 1
                  FROM cluster_inventory ci
                  WHERE ci.data_plane_id = dp.id
                    AND ci.released_at IS NULL
              )
            ORDER BY dp.created_at
            LIMIT $1
            "#,
            limit
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(database_error(
            "list released data planes whose deployment is still deleting",
        ))?;

        Ok(ids.into_iter().map(DataPlaneId).collect())
    }
}
