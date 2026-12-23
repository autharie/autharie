use std::time::Duration;

use autharie_domain::{
    CoreError,
    billing::{EndReason, lifecycle::SubscriptionLifecycle},
    dataplane::{
        cloud_provider::Provider,
        entities::DataPlane,
        ports::DataPlaneRepository,
        provisioner::ProvisionTarget,
        shape::ClusterShape,
        value_objects::{
            Capacity, ClaimRenewal, DataPlaneAllocation, DataPlaneId, DeploymentResources, Region,
        },
    },
    deployments::{DeploymentId, distribution::Distribution, ports::DeploymentRepository},
    generate_uuid_v7,
};
use autharie_persistence::{SharedTx, with_tx};
use autharie_postgres::{
    billing::{
        PostgresBillingAccountRepository, PostgresSubscriptionRepository, PostgresTierRepository,
    },
    dataplane::{PostgresClusterClaims, PostgresDataPlaneRepository},
    deployments::PostgresDeploymentRepository,
};
use chrono::Utc;
use sqlx::PgPool;
use tracing::error;
use uuid::Uuid;

use crate::{
    clusters::{ClaimedCluster, ClusterQueue, OverdueTeardown},
    infrastructure::role::permissions_in,
    policy::AuthariePolicy,
};

const MISSING_DEPLOYMENT: &str = "the deployment this cluster was for no longer exists";
const NOT_CUSTOMER_CLOUD: &str =
    "the deployment this cluster was for is not a customer cloud deployment";
const NO_BLUEPRINT: &str = "the cluster to build has no blueprint";
const NOT_BUILT_BY_THE_PLATFORM: &str = "the platform does not build this kind of cluster";

#[derive(Clone)]
pub struct PostgresClusterQueue {
    pool: PgPool,
    /// Written on every claim. A restarted process is another worker.
    worker: Uuid,
}

impl PostgresClusterQueue {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            worker: generate_uuid_v7(),
        }
    }

    /// The deleted deployments whose cluster still holds resources at its
    /// provider `grace` after the deletion. A plane whose provider is not
    /// known any more is skipped.
    pub async fn overdue_teardowns(
        &self,
        grace: chrono::Duration,
    ) -> Result<Vec<OverdueTeardown>, CoreError> {
        let rows = with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            PostgresClusterClaims::new(&tx)
                .overdue_teardowns(grace.as_seconds_f64())
                .await
        })
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(plane, deployment, provider, region, deleted_at)| {
                Some(OverdueTeardown {
                    data_plane_id: DataPlaneId(plane),
                    deployment_id: DeploymentId(deployment),
                    provider: Provider::parse(&provider)?,
                    region: Region::new(region),
                    deleted_at,
                })
            })
            .collect())
    }
}

async fn close_subscription_of_exclusive(
    tx: &SharedTx<'_>,
    id: &DataPlaneId,
) -> Result<(), CoreError> {
    let Some(data_plane) = PostgresDataPlaneRepository::new(tx).find_by_id(id).await? else {
        return Ok(());
    };
    let DataPlaneAllocation::Exclusive { deployment_id, .. } = data_plane.allocation else {
        return Ok(());
    };

    SubscriptionLifecycle::new(
        PostgresTierRepository::new(tx),
        PostgresSubscriptionRepository::new(tx),
        PostgresBillingAccountRepository::new(tx),
        AuthariePolicy::new(permissions_in(tx)),
    )
    .close_open(deployment_id, Utc::now(), EndReason::BuildFailure)
    .await?;

    Ok(())
}

async fn resolve(
    tx: &SharedTx<'_>,
    data_plane: DataPlane,
) -> Result<Result<ClaimedCluster, &'static str>, CoreError> {
    match data_plane.allocation {
        DataPlaneAllocation::Customer {
            deployment_id,
            credential_id,
            ..
        } => {
            let Some(deployment) = PostgresDeploymentRepository::new(tx)
                .get_by_id(deployment_id)
                .await?
            else {
                return Ok(Err(MISSING_DEPLOYMENT));
            };

            match deployment.distribution {
                Distribution::CustomerCloud { profile, .. } => Ok(Ok(ClaimedCluster {
                    data_plane,
                    target: ProvisionTarget::Customer {
                        credential_id,
                        profile,
                        deployment_id,
                    },
                    resources: deployment.resources,
                })),
                _ => Ok(Err(NOT_CUSTOMER_CLOUD)),
            }
        }
        DataPlaneAllocation::Exclusive { deployment_id, .. } => {
            let (Some(blueprint), Some(shape)) = (data_plane.blueprint, data_plane.shape.clone())
            else {
                return Ok(Err(NO_BLUEPRINT));
            };
            let Some(deployment) = PostgresDeploymentRepository::new(tx)
                .get_by_id(deployment_id)
                .await?
            else {
                return Ok(Err(MISSING_DEPLOYMENT));
            };

            Ok(Ok(ClaimedCluster {
                target: ProvisionTarget::Platform {
                    provider: data_plane.provider,
                    blueprint,
                    shape,
                },
                data_plane,
                resources: deployment.resources,
            }))
        }
        DataPlaneAllocation::Shared => {
            let (Some(blueprint), Some(shape)) = (data_plane.blueprint, data_plane.shape.clone())
            else {
                return Ok(Err(NO_BLUEPRINT));
            };
            let resources = DeploymentResources {
                cpu_millis: data_plane.capacity.cpu_millis(),
                memory_mib: data_plane.capacity.memory_mib(),
                storage_gib: data_plane.capacity.storage_gib(),
            };

            Ok(Ok(ClaimedCluster {
                target: ProvisionTarget::Platform {
                    provider: data_plane.provider,
                    blueprint,
                    shape,
                },
                data_plane,
                resources,
            }))
        }
        DataPlaneAllocation::Dedicated { .. } => Ok(Err(NOT_BUILT_BY_THE_PLATFORM)),
    }
}

impl ClusterQueue for PostgresClusterQueue {
    async fn claim(&self, lease: Duration, limit: u32) -> Result<Vec<ClaimedCluster>, CoreError> {
        with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            let claims = PostgresClusterClaims::of_worker(&tx, self.worker);
            let ids = claims
                .claim_provisioning(lease.as_secs_f64(), i64::from(limit))
                .await?;

            let data_planes = PostgresDataPlaneRepository::new(&tx);
            let mut claimed = Vec::with_capacity(ids.len());
            for id in ids {
                let Some(data_plane) = data_planes.find_by_id(&id).await? else {
                    continue;
                };
                match resolve(&tx, data_plane).await? {
                    Ok(cluster) => claimed.push(cluster),
                    Err(reason) => {
                        error!(data_plane_id = %id, reason, "a claimed data plane cannot be provisioned");
                        if claims.fail_provisioning(&id, reason).await? {
                            close_subscription_of_exclusive(&tx, &id).await?;
                        }
                    }
                }
            }
            Ok(claimed)
        })
        .await
    }

    async fn renew_claim(
        &self,
        id: &DataPlaneId,
        lease: Duration,
    ) -> Result<ClaimRenewal, CoreError> {
        with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            PostgresClusterClaims::of_worker(&tx, self.worker)
                .renew_provisioning(id, lease.as_secs_f64())
                .await
        })
        .await
    }

    async fn renew_reshape_claim(
        &self,
        id: &DataPlaneId,
        lease: Duration,
    ) -> Result<ClaimRenewal, CoreError> {
        with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            PostgresClusterClaims::of_worker(&tx, self.worker)
                .renew_reshape(id, lease.as_secs_f64())
                .await
        })
        .await
    }

    async fn complete(&self, data_plane: &DataPlane) -> Result<bool, CoreError> {
        with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            PostgresClusterClaims::of_worker(&tx, self.worker)
                .complete_provisioning(data_plane)
                .await
        })
        .await
    }

    async fn fail(&self, id: &DataPlaneId, reason: &str) -> Result<bool, CoreError> {
        with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            let failed = PostgresClusterClaims::of_worker(&tx, self.worker)
                .fail_provisioning(id, reason)
                .await?;
            if failed {
                close_subscription_of_exclusive(&tx, id).await?;
            }
            Ok(failed)
        })
        .await
    }

    async fn fail_silent(&self, silent_for: Duration) -> Result<Vec<DataPlaneId>, CoreError> {
        let reason = format!(
            "the cluster was built but its Herald did not call in within {} minutes",
            silent_for.as_secs() / 60
        );
        with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            let failed = PostgresClusterClaims::of_worker(&tx, self.worker)
                .fail_silent(silent_for.as_secs_f64(), &reason)
                .await?;
            for id in &failed {
                close_subscription_of_exclusive(&tx, id).await?;
            }
            Ok(failed)
        })
        .await
    }

    async fn begin_teardown(&self, id: &DataPlaneId) -> Result<(), CoreError> {
        with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            PostgresClusterClaims::new(&tx).begin_teardown(id).await
        })
        .await
    }

    async fn teardown_candidates(
        &self,
        retry_after: Duration,
        limit: u32,
    ) -> Result<Vec<DataPlane>, CoreError> {
        with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            let ids = PostgresClusterClaims::of_worker(&tx, self.worker)
                .teardown_candidates(retry_after.as_secs_f64(), i64::from(limit))
                .await?;

            let data_planes = PostgresDataPlaneRepository::new(&tx);
            let mut found = Vec::with_capacity(ids.len());
            for id in ids {
                if let Some(data_plane) = data_planes.find_by_id(&id).await? {
                    found.push(data_plane);
                }
            }
            Ok(found)
        })
        .await
    }

    async fn disable(&self, id: &DataPlaneId) -> Result<bool, CoreError> {
        with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            PostgresClusterClaims::of_worker(&tx, self.worker)
                .disable(id)
                .await
        })
        .await
    }

    async fn awaiting_deletion(&self, limit: u32) -> Result<Vec<DataPlaneId>, CoreError> {
        with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            PostgresClusterClaims::of_worker(&tx, self.worker)
                .awaiting_deletion(i64::from(limit))
                .await
        })
        .await
    }

    async fn confirm_deleted(&self, id: &DataPlaneId) -> Result<bool, CoreError> {
        with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            let Some(data_plane) = PostgresDataPlaneRepository::new(&tx).find_by_id(id).await?
            else {
                return Ok(false);
            };
            let (DataPlaneAllocation::Customer { deployment_id, .. }
            | DataPlaneAllocation::Exclusive { deployment_id, .. }) = data_plane.allocation
            else {
                return Ok(false);
            };

            let deployments = PostgresDeploymentRepository::new(&tx);
            let Some(mut deployment) = deployments.get_for_update(deployment_id).await? else {
                return Ok(false);
            };
            if !deployment.confirm_deletion(Utc::now()) {
                return Ok(false);
            }
            deployments.update(deployment).await?;
            Ok(true)
        })
        .await
    }

    async fn removable(&self, limit: u32) -> Result<Vec<DataPlaneId>, CoreError> {
        with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            PostgresClusterClaims::of_worker(&tx, self.worker)
                .removable(i64::from(limit))
                .await
        })
        .await
    }

    async fn remove_released(&self, id: &DataPlaneId) -> Result<bool, CoreError> {
        with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            PostgresClusterClaims::of_worker(&tx, self.worker)
                .remove_released(id)
                .await
        })
        .await
    }

    async fn claim_reshapes(
        &self,
        lease: Duration,
        limit: u32,
    ) -> Result<Vec<DataPlane>, CoreError> {
        with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            let ids = PostgresClusterClaims::of_worker(&tx, self.worker)
                .claim_reshapes(lease.as_secs_f64(), i64::from(limit))
                .await?;

            let data_planes = PostgresDataPlaneRepository::new(&tx);
            let mut found = Vec::with_capacity(ids.len());
            for id in ids {
                if let Some(data_plane) = data_planes.find_by_id(&id).await? {
                    found.push(data_plane);
                }
            }
            Ok(found)
        })
        .await
    }

    async fn complete_reshape(
        &self,
        id: &DataPlaneId,
        shape: &ClusterShape,
        capacity: &Capacity,
    ) -> Result<bool, CoreError> {
        with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            PostgresClusterClaims::of_worker(&tx, self.worker)
                .complete_reshape(id, shape, capacity)
                .await
        })
        .await
    }

    async fn defer_reshape(
        &self,
        id: &DataPlaneId,
        reason: &str,
        retry_after: Duration,
    ) -> Result<bool, CoreError> {
        with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            PostgresClusterClaims::of_worker(&tx, self.worker)
                .defer_reshape(id, reason, retry_after.as_secs_f64())
                .await
        })
        .await
    }

    async fn fail_reshape(&self, id: &DataPlaneId, reason: &str) -> Result<bool, CoreError> {
        with_tx(&self.pool, autharie_postgres::map_sqlx_error, async |tx| {
            PostgresClusterClaims::of_worker(&tx, self.worker)
                .fail_reshape(id, reason)
                .await
        })
        .await
    }
}
