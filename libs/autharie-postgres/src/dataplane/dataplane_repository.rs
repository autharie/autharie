use std::net::IpAddr;

use chrono::{DateTime, Utc};
use sqlx::FromRow;
use uuid::Uuid;

use autharie_domain::dataplane::herald_identity::HeraldBinding;
use autharie_domain::{
    CoreError,
    dataplane::{
        blueprint::ClusterBlueprint,
        cloud_provider::Provider,
        credential::CloudCredentialId,
        credential_repository::DataPlaneFailures,
        entities::DataPlane,
        location::LocationUse,
        ports::{DataPlaneRepository, Removal},
        shape::ClusterShape,
        value_objects::{
            Capacity, DataPlaneAllocation, DataPlaneId, DataPlaneMode, DataPlaneStatus,
            DeploymentResources, PlacementPolicy, PlacementRequest, PlaneLoad, PlaneLocation,
            Region,
        },
    },
    deployments::DeploymentId,
    organisation::OrganisationId,
    version::Version,
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

use super::platform_location_repository::PostgresPlatformLocationRepository;

const FLEET_CAP_LOCK: &str = "platform-fleet-cap";

pub(super) async fn serialise_fleet(tx: &SharedTx<'_>) -> Result<(), CoreError> {
    let mut tx = tx.lock().await;

    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(FLEET_CAP_LOCK)
        .execute(&mut ***tx)
        .await
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to serialise the fleet cap check: {}", e),
        })?;

    Ok(())
}

#[derive(FromRow)]
struct DataPlaneRow {
    id: Uuid,
    mode: String,
    organisation_id: Option<Uuid>,
    region: String,
    status: String,
    capacity_cpu_millis: i32,
    capacity_memory_mib: i32,
    capacity_storage_gib: i32,
    capacity_max_deployments: Option<i32>,
    last_seen_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    operator_version: Option<String>,
    herald_client_id: Option<String>,
    herald_subject: Option<String>,
    gateway_address: Option<String>,
    deployment_id: Option<Uuid>,
    credential_id: Option<Uuid>,
    failure_reason: Option<String>,
    blueprint: Option<String>,
    egress_address: Option<String>,
    node_type: Option<String>,
    min_nodes: Option<i32>,
    max_nodes: Option<i32>,
    volume_gib: Option<i32>,
    pending_shape: Option<serde_json::Value>,
    reshape_failure: Option<String>,
    provider: String,
}

impl DataPlaneRow {
    fn into_dataplane(self) -> Result<DataPlane, CoreError> {
        let allocation = parse_allocation(
            &self.mode,
            self.organisation_id,
            self.deployment_id,
            self.credential_id,
        )?;
        let status = parse_status(&self.status)?;
        let capacity = Capacity::new(
            self.capacity_cpu_millis as u32,
            self.capacity_memory_mib as u32,
            self.capacity_storage_gib as u32,
        )?;
        let capacity = match self.capacity_max_deployments {
            Some(max_deployments) => capacity.with_max_deployments(max_deployments as u32)?,
            None => capacity,
        };
        let operator_version = self
            .operator_version
            .map(|raw| {
                Version::parse(&raw).map_err(|e| {
                    CoreError::InternalError(format!(
                        "data plane {} has an unreadable operator version: {e}",
                        self.id
                    ))
                })
            })
            .transpose()?;

        let blueprint = self
            .blueprint
            .as_deref()
            .map(str::parse::<ClusterBlueprint>)
            .transpose()?;
        let egress_address = self
            .egress_address
            .as_deref()
            .map(|raw| {
                raw.parse::<IpAddr>().map_err(|e| {
                    CoreError::InternalError(format!(
                        "data plane {} has an unreadable egress address: {e}",
                        self.id
                    ))
                })
            })
            .transpose()?;

        let shape = match (
            self.node_type,
            self.min_nodes,
            self.max_nodes,
            self.volume_gib,
        ) {
            (Some(node_type), Some(min_nodes), Some(max_nodes), Some(volume_gib)) => {
                Some(ClusterShape {
                    node_type,
                    min_nodes: shape_amount(min_nodes)?,
                    max_nodes: shape_amount(max_nodes)?,
                    volume_gib: shape_amount(volume_gib)?,
                })
            }
            _ => None,
        };
        let pending_shape = self
            .pending_shape
            .map(|raw| {
                serde_json::from_value::<ClusterShape>(raw).map_err(|e| {
                    CoreError::InternalError(format!(
                        "data plane {} has an unreadable pending shape: {e}",
                        self.id
                    ))
                })
            })
            .transpose()?;

        Ok(DataPlane {
            blueprint,
            egress_address,
            shape,
            pending_shape,
            reshape_failure: self.reshape_failure,
            provider: Provider::parse(&self.provider).ok_or_else(|| {
                CoreError::InternalError(format!(
                    "data plane {} has an unknown provider '{}'",
                    self.id, self.provider
                ))
            })?,
            id: DataPlaneId(self.id),
            allocation,
            region: Region::new(self.region),
            status,
            capacity,
            last_seen_at: self.last_seen_at,
            created_at: self.created_at,
            // Both or neither, which the schema enforces, so a half-written
            // binding is a row that could not have been written rather than
            // something this has to have an opinion about.
            herald: self
                .herald_client_id
                .zip(self.herald_subject)
                .map(|(client_id, subject)| HeraldBinding { client_id, subject }),
            operator_version,
            gateway_address: self.gateway_address,
            failure_reason: self.failure_reason,
        })
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = DataPlane, backend = Postgres)]
pub struct PostgresDataPlaneRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresDataPlaneRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

impl PostgresDataPlaneRepository<'_> {
    /// Keeps the load of a data plane from changing until the transaction ends:
    /// whoever adds to it, or measures it before adding to it, takes this first.
    async fn hold_load(&self, id: &DataPlaneId) -> Result<(), CoreError> {
        {
            let mut tx = self.tx.lock().await;
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                .bind(format!("data-plane-load:{}", id.0))
                .execute(&mut ***tx)
                .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to serialise the load of a data plane: {}", e),
        })?;

        Ok(())
    }

    async fn candidate(&self, request: &PlacementRequest) -> Result<Option<DataPlane>, CoreError> {
        let mode = mode_to_row(request.mode);
        let cpu = i64::from(request.resources.cpu_millis);
        let memory = i64::from(request.resources.memory_mib);
        let storage = i64::from(request.resources.storage_gib);
        let organisation_id = request.organisation_id.0;
        let blueprint = request.blueprint.map(ClusterBlueprint::as_str);
        let provider = request.provider.as_ref().map(Provider::as_str);

        // The ordering is the policy, expressed as a sign rather than as two
        // near-identical queries: least-used first spreads, most-used first
        // packs. sqlx checks the statement at compile time, so it cannot be
        // interpolated.
        let ordering = match request.policy {
            PlacementPolicy::Spread => 1_i64,
            PlacementPolicy::Pack => -1_i64,
        };

        let mut tx = self.tx.lock().await;

        // Two statements rather than one with an optional predicate: the
        // region filter changes the parameter positions, and sqlx checks each
        // query against the schema at compile time.
        let row = match &request.region {
            Some(region) => {
                sqlx::query_as!(
                    DataPlaneRow,
                    r#"
                    SELECT dp.id,
                           dp.mode,
                           dp.organisation_id,
                           dp.region,
                           dp.status,
                           dp.capacity_cpu_millis,
                           dp.capacity_memory_mib,
                           dp.capacity_storage_gib,
                           dp.capacity_max_deployments,
                           dp.last_seen_at,
                           dp.created_at,
                           dp.operator_version,
                           dp.herald_client_id,
                           dp.herald_subject,
                           dp.gateway_address,
                           dp.deployment_id,
                           dp.credential_id,
                           dp.failure_reason,
                           dp.blueprint,
                           dp.egress_address,
                           dp.node_type,
                           dp.min_nodes,
                           dp.max_nodes,
                           dp.volume_gib,
                           dp.pending_shape,
                           dp.reshape_failure,
                           dp.provider
                    FROM data_planes dp
                    LEFT JOIN deployments d
                      ON d.dataplane_id = dp.id
                     AND d.deleted_at IS NULL
                    WHERE dp.region = $1
                      AND dp.mode = $6
                      AND dp.status = 'active'
                      AND dp.last_seen_at >= $5
                      AND (dp.mode = 'shared' OR dp.organisation_id = $8)
                      AND (dp.mode <> 'shared'
                           OR NOT EXISTS (SELECT 1 FROM data_plane_organisations a
                                          WHERE a.data_plane_id = dp.id)
                           OR EXISTS (SELECT 1 FROM data_plane_organisations a
                                      WHERE a.data_plane_id = dp.id
                                        AND a.organisation_id = $8))
                      AND (dp.mode <> 'shared' OR dp.blueprint IS NOT DISTINCT FROM $9::text)
                      AND ($10::text IS NULL OR dp.provider = $10)
                    GROUP BY dp.id, dp.mode, dp.organisation_id, dp.region, dp.status,
                             dp.capacity_cpu_millis, dp.capacity_memory_mib,
                             dp.capacity_storage_gib, dp.capacity_max_deployments,
                             dp.last_seen_at, dp.created_at, dp.operator_version
                    HAVING dp.capacity_cpu_millis - COALESCE(SUM(d.cpu_millis), 0) >= $2
                       AND dp.capacity_memory_mib - COALESCE(SUM(d.memory_mib), 0) >= $3
                       AND dp.capacity_storage_gib - COALESCE(SUM(d.storage_gib), 0) >= $4
                       AND (dp.capacity_max_deployments IS NULL
                            OR dp.capacity_max_deployments - COUNT(d.id) >= 1)
                    ORDER BY COALESCE(SUM(d.storage_gib), 0) * $7 ASC
                    LIMIT 1
                    "#,
                    region.as_str(),
                    cpu,
                    memory,
                    storage,
                    request.seen_since,
                    mode,
                    ordering,
                    organisation_id,
                    blueprint,
                    provider
                )
                .fetch_optional(&mut ***tx)
                .await
            }
            None => {
                sqlx::query_as!(
                    DataPlaneRow,
                    r#"
                    SELECT dp.id,
                           dp.mode,
                           dp.organisation_id,
                           dp.region,
                           dp.status,
                           dp.capacity_cpu_millis,
                           dp.capacity_memory_mib,
                           dp.capacity_storage_gib,
                           dp.capacity_max_deployments,
                           dp.last_seen_at,
                           dp.created_at,
                           dp.operator_version,
                           dp.herald_client_id,
                           dp.herald_subject,
                           dp.gateway_address,
                           dp.deployment_id,
                           dp.credential_id,
                           dp.failure_reason,
                           dp.blueprint,
                           dp.egress_address,
                           dp.node_type,
                           dp.min_nodes,
                           dp.max_nodes,
                           dp.volume_gib,
                           dp.pending_shape,
                           dp.reshape_failure,
                           dp.provider
                    FROM data_planes dp
                    LEFT JOIN deployments d
                      ON d.dataplane_id = dp.id
                     AND d.deleted_at IS NULL
                    WHERE dp.mode = $5
                      AND dp.status = 'active'
                      AND dp.last_seen_at >= $4
                      AND (dp.mode = 'shared' OR dp.organisation_id = $7)
                      AND (dp.mode <> 'shared'
                           OR NOT EXISTS (SELECT 1 FROM data_plane_organisations a
                                          WHERE a.data_plane_id = dp.id)
                           OR EXISTS (SELECT 1 FROM data_plane_organisations a
                                      WHERE a.data_plane_id = dp.id
                                        AND a.organisation_id = $7))
                      AND (dp.mode <> 'shared' OR dp.blueprint IS NOT DISTINCT FROM $8::text)
                      AND ($9::text IS NULL OR dp.provider = $9)
                    GROUP BY dp.id, dp.mode, dp.organisation_id, dp.region, dp.status,
                             dp.capacity_cpu_millis, dp.capacity_memory_mib,
                             dp.capacity_storage_gib, dp.capacity_max_deployments,
                             dp.last_seen_at, dp.created_at, dp.operator_version
                    HAVING dp.capacity_cpu_millis - COALESCE(SUM(d.cpu_millis), 0) >= $1
                       AND dp.capacity_memory_mib - COALESCE(SUM(d.memory_mib), 0) >= $2
                       AND dp.capacity_storage_gib - COALESCE(SUM(d.storage_gib), 0) >= $3
                       AND (dp.capacity_max_deployments IS NULL
                            OR dp.capacity_max_deployments - COUNT(d.id) >= 1)
                    ORDER BY COALESCE(SUM(d.storage_gib), 0) * $6 ASC
                    LIMIT 1
                    "#,
                    cpu,
                    memory,
                    storage,
                    request.seen_since,
                    mode,
                    ordering,
                    organisation_id,
                    blueprint,
                    provider
                )
                .fetch_optional(&mut ***tx)
                .await
            }
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to find available data plane: {}", e),
        })?;

        row.map(|row| row.into_dataplane()).transpose()
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl DataPlaneRepository for PostgresDataPlaneRepository<'_> {
    async fn find_by_id(&self, id: &DataPlaneId) -> Result<Option<DataPlane>, CoreError> {
        let row = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                DataPlaneRow,
                r#"
            SELECT id,
                   mode,
                   organisation_id,
                   region,
                   status,
                   capacity_cpu_millis,
                   capacity_memory_mib,
                   capacity_storage_gib,
                   capacity_max_deployments,
                   last_seen_at,
                   created_at,
                   operator_version,
                   herald_client_id,
                   herald_subject,
                   gateway_address,
                   deployment_id,
                   credential_id,
                   failure_reason,
                   blueprint,
                   egress_address,
                   node_type,
                   min_nodes,
                   max_nodes,
                   volume_gib,
                   pending_shape,
                   reshape_failure,
                   provider
            FROM data_planes
            WHERE id = $1
            "#,
                id.0
            )
            .fetch_optional(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to find data plane by id: {}", e),
        })?;

        row.map(|row| row.into_dataplane()).transpose()
    }

    async fn find_by_herald_subject(&self, subject: &str) -> Result<Option<DataPlane>, CoreError> {
        let row = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                DataPlaneRow,
                r#"
            SELECT id,
                   mode,
                   organisation_id,
                   region,
                   status,
                   capacity_cpu_millis,
                   capacity_memory_mib,
                   capacity_storage_gib,
                   capacity_max_deployments,
                   last_seen_at,
                   created_at,
                   operator_version,
                   herald_client_id,
                   herald_subject,
                   gateway_address,
                   deployment_id,
                   credential_id,
                   failure_reason,
                   blueprint,
                   egress_address,
                   node_type,
                   min_nodes,
                   max_nodes,
                   volume_gib,
                   pending_shape,
                   reshape_failure,
                   provider
            FROM data_planes
            WHERE herald_subject = $1
            "#,
                subject
            )
            .fetch_optional(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to resolve the data plane speaking: {e}"),
        })?;

        row.map(DataPlaneRow::into_dataplane).transpose()
    }

    async fn find_active_shared_by_region(
        &self,
        region: &Region,
    ) -> Result<Vec<DataPlane>, CoreError> {
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                DataPlaneRow,
                r#"
            SELECT id,
                   mode,
                   organisation_id,
                   region,
                   status,
                   capacity_cpu_millis,
                   capacity_memory_mib,
                   capacity_storage_gib,
                   capacity_max_deployments,
                   last_seen_at,
                   created_at,
                   operator_version,
                   herald_client_id,
                   herald_subject,
                   gateway_address,
                   deployment_id,
                   credential_id,
                   failure_reason,
                   blueprint,
                   egress_address,
                   node_type,
                   min_nodes,
                   max_nodes,
                   volume_gib,
                   pending_shape,
                   reshape_failure,
                   provider
            FROM data_planes
            WHERE region = $1
              AND mode = 'shared'
              AND status = 'active'
            "#,
                region.as_str()
            )
            .fetch_all(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to list active shared data planes: {}", e),
        })?;

        rows.into_iter().map(|row| row.into_dataplane()).collect()
    }

    async fn find_available(
        &self,
        request: PlacementRequest,
    ) -> Result<Option<DataPlane>, CoreError> {
        let mut held = Vec::new();

        // Somebody else may take the last place between the search and the
        // lock, so a plane is only answered once it is still the one found
        // while it is held.
        loop {
            let Some(dataplane) = self.candidate(&request).await? else {
                return Ok(None);
            };
            if held.contains(&dataplane.id) {
                return Ok(Some(dataplane));
            }
            self.hold_load(&dataplane.id).await?;
            held.push(dataplane.id);
        }
    }

    async fn list_all(&self) -> Result<Vec<DataPlane>, CoreError> {
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                DataPlaneRow,
                r#"
            SELECT id,
                   mode,
                   organisation_id,
                   region,
                   status,
                   capacity_cpu_millis,
                   capacity_memory_mib,
                   capacity_storage_gib,
                   capacity_max_deployments,
                   last_seen_at,
                   created_at,
                   operator_version,
                   herald_client_id,
                   herald_subject,
                   gateway_address,
                   deployment_id,
                   credential_id,
                   failure_reason,
                   blueprint,
                   egress_address,
                   node_type,
                   min_nodes,
                   max_nodes,
                   volume_gib,
                   pending_shape,
                   reshape_failure,
                   provider
            FROM data_planes
            ORDER BY region ASC, id ASC
            "#
            )
            .fetch_all(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to list data planes: {}", e),
        })?;

        rows.into_iter().map(|row| row.into_dataplane()).collect()
    }

    async fn current_load(&self, id: &DataPlaneId) -> Result<u32, CoreError> {
        let count: i64 = {
            let mut tx = self.tx.lock().await;
            sqlx::query_scalar!(
                r#"
            SELECT COUNT(*)::BIGINT as "count!"
            FROM deployments
            WHERE dataplane_id = $1
              AND deleted_at IS NULL
            "#,
                id.0
            )
            .fetch_one(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to fetch data plane load: {}", e),
        })?;

        u32::try_from(count).map_err(|_| {
            CoreError::InternalError(format!("Invalid data plane load value: {}", count))
        })
    }

    async fn load_excluding(
        &self,
        id: &DataPlaneId,
        excluding: &DeploymentId,
    ) -> Result<Option<PlaneLoad>, CoreError> {
        self.hold_load(id).await?;

        let row = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
            SELECT dp.capacity_cpu_millis,
                   dp.capacity_memory_mib,
                   dp.capacity_storage_gib,
                   dp.capacity_max_deployments,
                   COALESCE(SUM(d.cpu_millis), 0)::BIGINT AS "used_cpu_millis!",
                   COALESCE(SUM(d.memory_mib), 0)::BIGINT AS "used_memory_mib!",
                   COALESCE(SUM(d.storage_gib), 0)::BIGINT AS "used_storage_gib!"
            FROM data_planes dp
            LEFT JOIN deployments d
              ON d.dataplane_id = dp.id
             AND d.deleted_at IS NULL
             AND d.id <> $2
            WHERE dp.id = $1
            GROUP BY dp.id
            "#,
                id.0,
                excluding.0
            )
            .fetch_optional(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to fetch the load of a data plane: {}", e),
        })?;

        let Some(row) = row else {
            return Ok(None);
        };

        let capacity = Capacity::new(
            row.capacity_cpu_millis as u32,
            row.capacity_memory_mib as u32,
            row.capacity_storage_gib as u32,
        )?;
        let capacity = match row.capacity_max_deployments {
            Some(max_deployments) => capacity.with_max_deployments(max_deployments as u32)?,
            None => capacity,
        };

        Ok(Some(PlaneLoad {
            capacity,
            used: DeploymentResources {
                cpu_millis: used_amount(row.used_cpu_millis)?,
                memory_mib: used_amount(row.used_memory_mib)?,
                storage_gib: used_amount(row.used_storage_gib)?,
            },
        }))
    }

    async fn save(&self, dataplane: &DataPlane) -> Result<(), CoreError> {
        let (mode, deployment_id, credential_id) = allocation_to_row(&dataplane.allocation);
        let egress_address = dataplane.egress_address.map(|address| address.to_string());
        let pending_shape = dataplane
            .pending_shape
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|e| {
                CoreError::InternalError(format!("Failed to encode the pending shape: {e}"))
            })?;
        let now = Utc::now();
        {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
            INSERT INTO data_planes (
                id,
                mode,
                region,
                status,
                organisation_id,
                capacity_cpu_millis,
                capacity_memory_mib,
                capacity_storage_gib,
                capacity_max_deployments,
                created_at,
                updated_at,
                herald_client_id,
                herald_subject,
                gateway_address,
                deployment_id,
                credential_id,
                failure_reason,
                blueprint,
                egress_address,
                node_type,
                min_nodes,
                max_nodes,
                volume_gib,
                pending_shape,
                reshape_failure,
                provider
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, $24, $25, $26)
            ON CONFLICT (id)
            DO UPDATE SET
                mode = $2,
                region = $3,
                status = $4,
                organisation_id = $5,
                capacity_cpu_millis = $6,
                capacity_memory_mib = $7,
                capacity_storage_gib = $8,
                capacity_max_deployments = $9,
                updated_at = $11,
                herald_client_id = $12,
                herald_subject = $13,
                gateway_address = $14,
                deployment_id = $15,
                credential_id = $16,
                failure_reason = $17,
                pending_shape = $24,
                reshape_failure = $25,
                -- A new shape requested over one that is waiting for its next
                -- attempt does not wait for that attempt.
                reshape_claimed_until = CASE
                    WHEN data_planes.reshape_failure IS NOT NULL AND $25::text IS NULL THEN NULL
                    ELSE data_planes.reshape_claimed_until
                END
            "#,
                dataplane.id.0,
                mode,
                dataplane.region.as_str(),
                status_to_string(dataplane.status),
                dataplane.allocation.owner().map(|id| id.0),
                dataplane.capacity.cpu_millis() as i32,
                dataplane.capacity.memory_mib() as i32,
                dataplane.capacity.storage_gib() as i32,
                dataplane.capacity.max_deployments().map(|n| n as i32),
                now,
                now,
                dataplane.herald.as_ref().map(|herald| &herald.client_id),
                dataplane.herald.as_ref().map(|herald| &herald.subject),
                dataplane.gateway_address.as_deref(),
                deployment_id,
                credential_id,
                dataplane.failure_reason.as_deref(),
                dataplane.blueprint.map(ClusterBlueprint::as_str),
                egress_address,
                dataplane.shape.as_ref().map(|shape| shape.node_type.as_str()),
                dataplane.shape.as_ref().map(|shape| shape.min_nodes as i32),
                dataplane.shape.as_ref().map(|shape| shape.max_nodes as i32),
                dataplane.shape.as_ref().map(|shape| shape.volume_gib as i32),
                pending_shape,
                dataplane.reshape_failure.as_deref(),
                dataplane.provider.as_str(),
            )
            .execute(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to save data plane: {}", e),
        })?;

        Ok(())
    }

    async fn location_use(
        &self,
        provider: Provider,
        region: &Region,
    ) -> Result<Option<LocationUse>, CoreError> {
        serialise_fleet(&self.tx).await?;

        PostgresPlatformLocationRepository::new(&self.tx)
            .one(provider, region)
            .await
    }

    async fn platform_locations(&self) -> Result<Vec<LocationUse>, CoreError> {
        PostgresPlatformLocationRepository::new(&self.tx)
            .all()
            .await
    }

    async fn nodes_in_use(&self) -> Result<u32, CoreError> {
        serialise_fleet(&self.tx).await?;

        let mut tx = self.tx.lock().await;

        let nodes = sqlx::query_scalar!(
            r#"
            SELECT COALESCE(
                       SUM(GREATEST(
                           dp.max_nodes,
                           COALESCE((dp.pending_shape ->> 'max_nodes')::INTEGER, 0)
                       )),
                       0
                   )::BIGINT AS "nodes!"
            FROM data_planes dp
            WHERE dp.blueprint IS NOT NULL
              AND (dp.status = 'provisioning'
                   OR EXISTS (
                       SELECT 1
                       FROM cluster_inventory ci
                       WHERE ci.data_plane_id = dp.id
                         AND ci.released_at IS NULL
                   ))
            "#
        )
        .fetch_one(&mut ***tx)
        .await
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to count the nodes in use: {}", e),
        })?;

        u32::try_from(nodes)
            .map_err(|_| CoreError::InternalError(format!("Invalid nodes in use: {nodes}")))
    }

    async fn remove(&self, id: &DataPlaneId) -> Result<Removal, CoreError> {
        let mut tx = self.tx.lock().await;

        let unreleased = sqlx::query_scalar!(
            r#"
            SELECT EXISTS (
                SELECT 1
                FROM cluster_inventory
                WHERE data_plane_id = $1
                  AND released_at IS NULL
            ) AS "unreleased!"
            "#,
            id.0
        )
        .fetch_one(&mut ***tx)
        .await
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to read the infrastructure of a data plane: {}", e),
        })?;

        if unreleased {
            return Ok(Removal::InfrastructureRemains);
        }

        sqlx::query!("DELETE FROM data_planes WHERE id = $1", id.0)
            .execute(&mut ***tx)
            .await
            .map_err(|e| CoreError::DatabaseError {
                message: format!("Failed to remove a data plane: {}", e),
            })?;

        Ok(Removal::Removed)
    }

    async fn touch_last_seen(
        &self,
        id: &DataPlaneId,
        at: DateTime<Utc>,
        operator_version: Option<Version>,
        gateway_address: Option<String>,
    ) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;
        let operator_version = operator_version.map(|version| version.to_string());

        // GREATEST, not a blind assignment: heartbeats can arrive out of order
        // when a data plane retries a request whose response was lost, and a
        // stale one must not move the timestamp backwards.
        //
        // The status promotion is in the same statement rather than a second
        // round trip, so a data plane whose cluster is built can never be
        // observed as reporting and still provisioning.
        //
        // Only `provisioning` is promoted. `draining` and `disabled` are
        // decisions an operator made, and a cluster that keeps reporting while
        // being drained is exactly the expected behaviour -- promoting it would
        // undo the drain on the next heartbeat. `failed` stays put too: it
        // records that provisioning did not complete, and reviving it silently
        // would hide a half-built cluster.
        //
        // Nor is a plane the worker still holds: Herald starts before the rest
        // of the chart is ready, so its first heartbeats arrive during the
        // build, which can still fail or be started over. The first one after
        // the build promotes it.
        //
        // operator_version and gateway_address are both COALESCEd rather than
        // assigned: a heartbeat that does not carry one is a stale Herald
        // binary or a cycle that could not read it, not evidence the fact
        // changed, so the last reported value is kept either way.
        let affected = sqlx::query!(
            r#"
            UPDATE data_planes
            SET last_seen_at = GREATEST(COALESCE(last_seen_at, $2), $2),
                status = CASE
                    WHEN status = 'provisioning' AND provisioning_claimed_until IS NULL
                    THEN 'active'
                    ELSE status
                END,
                operator_version = COALESCE($3, operator_version),
                gateway_address = COALESCE($4, gateway_address),
                updated_at = $2
            WHERE id = $1
            "#,
            id.0,
            at,
            operator_version,
            gateway_address,
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to record data plane heartbeat: {}", e),
        })?
        .rows_affected();

        Ok(affected > 0)
    }

    async fn shared_locations(
        &self,
        request: PlacementRequest,
    ) -> Result<Vec<PlaneLocation>, CoreError> {
        let cpu = i64::from(request.resources.cpu_millis);
        let memory = i64::from(request.resources.memory_mib);
        let storage = i64::from(request.resources.storage_gib);
        let blueprint = request.blueprint.map(ClusterBlueprint::as_str);

        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                SELECT planes.provider AS "provider!",
                       planes.region AS "region!",
                       bool_or(planes.has_room) AS "has_room!"
                FROM (
                    SELECT dp.provider,
                           dp.region,
                           (dp.capacity_cpu_millis - COALESCE(SUM(d.cpu_millis), 0) >= $1
                            AND dp.capacity_memory_mib - COALESCE(SUM(d.memory_mib), 0) >= $2
                            AND dp.capacity_storage_gib - COALESCE(SUM(d.storage_gib), 0) >= $3
                            AND (dp.capacity_max_deployments IS NULL
                                 OR dp.capacity_max_deployments - COUNT(d.id) >= 1)) AS has_room
                    FROM data_planes dp
                    LEFT JOIN deployments d
                      ON d.dataplane_id = dp.id
                     AND d.deleted_at IS NULL
                    WHERE dp.mode = 'shared'
                      AND dp.status = 'active'
                      AND dp.last_seen_at >= $4
                      AND dp.blueprint IS NOT DISTINCT FROM $5::text
                      AND (NOT EXISTS (SELECT 1 FROM data_plane_organisations a
                                       WHERE a.data_plane_id = dp.id)
                           OR EXISTS (SELECT 1 FROM data_plane_organisations a
                                      WHERE a.data_plane_id = dp.id
                                        AND a.organisation_id = $6))
                    GROUP BY dp.id
                ) planes
                GROUP BY planes.provider, planes.region
                ORDER BY planes.provider, planes.region
                "#,
                cpu,
                memory,
                storage,
                request.seen_since,
                blueprint,
                request.organisation_id.0
            )
            .fetch_all(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to list the shared data plane locations: {}", e),
        })?;

        rows.into_iter()
            .map(|row| {
                Ok(PlaneLocation {
                    provider: Provider::parse(&row.provider).ok_or_else(|| {
                        CoreError::InternalError(format!(
                            "a data plane has an unknown provider '{}'",
                            row.provider
                        ))
                    })?,
                    region: Region::new(row.region),
                    has_room: row.has_room,
                })
            })
            .collect()
    }

    async fn region_is_served(&self, region: &Region) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;

        // EXISTS, not a count: the question is whether the region is served at
        // all, and it is only asked once placement has already failed.
        let exists = sqlx::query_scalar!(
            r#"
            SELECT EXISTS (
                SELECT 1 FROM data_planes WHERE region = $1 AND mode NOT IN ('customer', 'exclusive')
            ) AS "exists!"
            "#,
            region.as_str()
        )
        .fetch_one(&mut ***tx)
        .await
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to check whether region is served: {}", e),
        })?;

        Ok(exists)
    }

    async fn region_blocked_by_deployment_count(
        &self,
        region: &Region,
        mode: DataPlaneMode,
        resources: DeploymentResources,
    ) -> Result<bool, CoreError> {
        let mode = mode_to_row(mode);
        let cpu = i64::from(resources.cpu_millis);
        let memory = i64::from(resources.memory_mib);
        let storage = i64::from(resources.storage_gib);

        let mut tx = self.tx.lock().await;

        // The same shape `find_available` filters by, minus the count
        // predicate and plus its inverse: a plane that fits `resources` but
        // whose deployment count already reached its bound. Asked only once
        // placement has already failed, same as `region_is_served`.
        let exists = sqlx::query_scalar!(
            r#"
            SELECT EXISTS (
                SELECT 1
                FROM data_planes dp
                LEFT JOIN deployments d
                  ON d.dataplane_id = dp.id
                 AND d.deleted_at IS NULL
                WHERE dp.region = $1
                  AND dp.mode = $5
                  AND dp.status = 'active'
                  AND dp.capacity_max_deployments IS NOT NULL
                GROUP BY dp.id
                HAVING dp.capacity_cpu_millis - COALESCE(SUM(d.cpu_millis), 0) >= $2
                   AND dp.capacity_memory_mib - COALESCE(SUM(d.memory_mib), 0) >= $3
                   AND dp.capacity_storage_gib - COALESCE(SUM(d.storage_gib), 0) >= $4
                   AND dp.capacity_max_deployments - COUNT(d.id) < 1
            ) AS "exists!"
            "#,
            region.as_str(),
            cpu,
            memory,
            storage,
            mode
        )
        .fetch_one(&mut ***tx)
        .await
        .map_err(|e| CoreError::DatabaseError {
            message: format!(
                "Failed to check whether the region is blocked by deployment count: {}",
                e
            ),
        })?;

        Ok(exists)
    }

    async fn find_dedicated_for_organisation(
        &self,
        organisation_id: &OrganisationId,
        region: &Region,
    ) -> Result<Option<DataPlane>, CoreError> {
        // Deliberately no status or last_seen_at filter, unlike
        // `find_available`: this runs *before* provisioning, to catch a
        // cluster that exists but has not reported yet.
        let row = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                DataPlaneRow,
                r#"
            SELECT id,
                   mode,
                   organisation_id,
                   region,
                   status,
                   capacity_cpu_millis,
                   capacity_memory_mib,
                   capacity_storage_gib,
                   capacity_max_deployments,
                   last_seen_at,
                   created_at,
                   operator_version,
                   herald_client_id,
                   herald_subject,
                   gateway_address,
                   deployment_id,
                   credential_id,
                   failure_reason,
                   blueprint,
                   egress_address,
                   node_type,
                   min_nodes,
                   max_nodes,
                   volume_gib,
                   pending_shape,
                   reshape_failure,
                   provider
            FROM data_planes
            WHERE region = $1
              AND mode = 'dedicated'
              AND organisation_id = $2
            "#,
                region.as_str(),
                organisation_id.0
            )
            .fetch_optional(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!(
                "Failed to find dedicated data plane for organisation: {}",
                e
            ),
        })?;

        row.map(|row| row.into_dataplane()).transpose()
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl DataPlaneFailures for PostgresDataPlaneRepository<'_> {
    async fn mark_failed(&self, id: &DataPlaneId, reason: &str) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;

        let affected = sqlx::query!(
            r#"
            UPDATE data_planes
            SET status = 'failed',
                failure_reason = $2,
                updated_at = $3
            WHERE id = $1
            "#,
            id.0,
            reason,
            Utc::now()
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to mark the data plane failed: {}", e),
        })?
        .rows_affected();

        Ok(affected > 0)
    }
}

fn shape_amount(value: i32) -> Result<u32, CoreError> {
    u32::try_from(value)
        .map_err(|_| CoreError::InternalError(format!("Invalid data plane shape value: {value}")))
}

fn used_amount(sum: i64) -> Result<u32, CoreError> {
    u32::try_from(sum)
        .map_err(|_| CoreError::InternalError(format!("Invalid data plane usage value: {}", sum)))
}

fn status_to_string(status: DataPlaneStatus) -> &'static str {
    match status {
        DataPlaneStatus::Provisioning => "provisioning",
        DataPlaneStatus::Active => "active",
        DataPlaneStatus::Draining => "draining",
        DataPlaneStatus::Disabled => "disabled",
        DataPlaneStatus::Failed => "failed",
    }
}

/// The inverse of `parse_mode`. Kept beside it so the two spellings cannot
/// drift apart.
fn mode_to_row(mode: DataPlaneMode) -> &'static str {
    match mode {
        DataPlaneMode::Shared => "shared",
        DataPlaneMode::Dedicated => "dedicated",
    }
}

fn allocation_to_row(
    allocation: &DataPlaneAllocation,
) -> (&'static str, Option<Uuid>, Option<Uuid>) {
    match allocation {
        DataPlaneAllocation::Shared => ("shared", None, None),
        DataPlaneAllocation::Dedicated { .. } => ("dedicated", None, None),
        DataPlaneAllocation::Exclusive { deployment_id, .. } => {
            ("exclusive", Some(deployment_id.0), None)
        }
        DataPlaneAllocation::Customer {
            deployment_id,
            credential_id,
            ..
        } => ("customer", Some(deployment_id.0), Some(credential_id.0)),
    }
}

fn parse_allocation(
    raw: &str,
    organisation_id: Option<Uuid>,
    deployment_id: Option<Uuid>,
    credential_id: Option<Uuid>,
) -> Result<DataPlaneAllocation, CoreError> {
    match (
        raw.to_ascii_lowercase().as_str(),
        organisation_id,
        deployment_id,
        credential_id,
    ) {
        ("shared", None, None, None) => Ok(DataPlaneAllocation::Shared),
        ("shared", ..) => Err(CoreError::InternalError(
            "shared data plane carries an owner".to_string(),
        )),
        ("dedicated", Some(id), None, None) => Ok(DataPlaneAllocation::Dedicated {
            organisation_id: OrganisationId(id),
        }),
        ("dedicated", ..) => Err(CoreError::InternalError(
            "dedicated data plane has no organisation or carries a customer cluster".to_string(),
        )),
        ("exclusive", Some(organisation), Some(deployment), None) => {
            Ok(DataPlaneAllocation::Exclusive {
                organisation_id: OrganisationId(organisation),
                deployment_id: DeploymentId(deployment),
            })
        }
        ("exclusive", ..) => Err(CoreError::InternalError(
            "exclusive data plane lacks its organisation or deployment, or carries a credential"
                .to_string(),
        )),
        ("customer", Some(organisation), Some(deployment), Some(credential)) => {
            Ok(DataPlaneAllocation::Customer {
                organisation_id: OrganisationId(organisation),
                deployment_id: DeploymentId(deployment),
                credential_id: CloudCredentialId(credential),
            })
        }
        ("customer", ..) => Err(CoreError::InternalError(
            "customer data plane lacks its organisation, deployment or credential".to_string(),
        )),
        (other, ..) => Err(CoreError::InternalError(format!(
            "Invalid data plane mode: {}",
            other
        ))),
    }
}

fn parse_status(raw: &str) -> Result<DataPlaneStatus, CoreError> {
    match raw.to_ascii_lowercase().as_str() {
        "provisioning" => Ok(DataPlaneStatus::Provisioning),
        "active" => Ok(DataPlaneStatus::Active),
        "draining" => Ok(DataPlaneStatus::Draining),
        "disabled" => Ok(DataPlaneStatus::Disabled),
        "failed" => Ok(DataPlaneStatus::Failed),
        other => Err(CoreError::InternalError(format!(
            "Invalid data plane status: {}",
            other
        ))),
    }
}
