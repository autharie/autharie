use autharie_domain::{
    CoreError,
    dataplane::{
        cloud_provider::Provider,
        location::{LocationUse, PlatformLocation, PlatformLocationRepository},
        value_objects::Region,
    },
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

use super::dataplane_repository::serialise_fleet;

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = PlatformLocation, backend = Postgres)]
pub struct PostgresPlatformLocationRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresPlatformLocationRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

struct LocationRow {
    provider: String,
    region: String,
    open: bool,
    max_clusters: Option<i32>,
    clusters_in_use: i64,
}

impl LocationRow {
    fn into_use(self) -> Result<LocationUse, CoreError> {
        let provider = Provider::parse(&self.provider).ok_or_else(|| {
            CoreError::InternalError(format!(
                "a platform location has an unknown provider '{}'",
                self.provider
            ))
        })?;

        Ok(LocationUse {
            location: PlatformLocation {
                provider,
                region: Region::new(self.region),
                open: self.open,
                max_clusters: self.max_clusters.map(|cap| cap.unsigned_abs()),
            },
            clusters_in_use: u32::try_from(self.clusters_in_use).map_err(|_| {
                CoreError::InternalError(format!(
                    "invalid clusters in use: {}",
                    self.clusters_in_use
                ))
            })?,
        })
    }
}

fn database(action: &'static str) -> impl Fn(sqlx::Error) -> CoreError {
    move |e| CoreError::DatabaseError {
        message: format!("Failed to {action}: {e}"),
    }
}

impl PostgresPlatformLocationRepository<'_> {
    pub(super) async fn all(&self) -> Result<Vec<LocationUse>, CoreError> {
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                LocationRow,
                r#"
                SELECT pl.provider AS "provider!",
                       pl.region AS "region!",
                       pl.open AS "open!",
                       pl.max_clusters,
                       (SELECT COUNT(*)
                        FROM data_planes dp
                        WHERE dp.blueprint IS NOT NULL
                          AND dp.provider = pl.provider
                          AND dp.region = pl.region
                          AND (dp.status = 'provisioning'
                               OR EXISTS (
                                   SELECT 1
                                   FROM cluster_inventory ci
                                   WHERE ci.data_plane_id = dp.id
                                     AND ci.released_at IS NULL
                               ))) AS "clusters_in_use!"
                FROM platform_locations pl
                ORDER BY pl.provider, pl.region
                "#
            )
            .fetch_all(&mut ***tx)
            .await
        }
        .map_err(database("list the platform locations"))?;

        rows.into_iter().map(LocationRow::into_use).collect()
    }

    pub(super) async fn one(
        &self,
        provider: Provider,
        region: &Region,
    ) -> Result<Option<LocationUse>, CoreError> {
        Ok(self
            .all()
            .await?
            .into_iter()
            .find(|found| found.location.provider == provider && found.location.region == *region))
    }
}

#[traced_queries]
impl PlatformLocationRepository for PostgresPlatformLocationRepository<'_> {
    async fn list(&self) -> Result<Vec<LocationUse>, CoreError> {
        self.all().await
    }

    async fn get(
        &self,
        provider: Provider,
        region: &Region,
    ) -> Result<Option<LocationUse>, CoreError> {
        self.one(provider, region).await
    }

    async fn upsert(&self, location: &PlatformLocation) -> Result<(), CoreError> {
        let max_clusters = location
            .max_clusters
            .map(|cap| {
                i32::try_from(cap)
                    .map_err(|_| CoreError::InternalError(format!("invalid cluster cap: {cap}")))
            })
            .transpose()?;

        {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                INSERT INTO platform_locations (provider, region, open, max_clusters, updated_at)
                VALUES ($1, $2, $3, $4, now())
                ON CONFLICT (provider, region) DO UPDATE
                    SET open = EXCLUDED.open,
                        max_clusters = EXCLUDED.max_clusters,
                        updated_at = EXCLUDED.updated_at
                "#,
                location.provider.as_str(),
                location.region.as_str(),
                location.open,
                max_clusters
            )
            .execute(&mut ***tx)
            .await
        }
        .map_err(database("store the platform location"))?;

        Ok(())
    }

    async fn delete(&self, provider: Provider, region: &Region) -> Result<(), CoreError> {
        {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                "DELETE FROM platform_locations WHERE provider = $1 AND region = $2",
                provider.as_str(),
                region.as_str()
            )
            .execute(&mut ***tx)
            .await
        }
        .map_err(database("delete the platform location"))?;

        Ok(())
    }

    async fn clusters_in_use(&self, provider: Provider, region: &Region) -> Result<u32, CoreError> {
        serialise_fleet(&self.tx).await?;

        let clusters = {
            let mut tx = self.tx.lock().await;
            sqlx::query_scalar!(
                r#"
                SELECT COUNT(*) AS "clusters!"
                FROM data_planes dp
                WHERE dp.blueprint IS NOT NULL
                  AND dp.provider = $1
                  AND dp.region = $2
                  AND (dp.status = 'provisioning'
                       OR EXISTS (
                           SELECT 1
                           FROM cluster_inventory ci
                           WHERE ci.data_plane_id = dp.id
                             AND ci.released_at IS NULL
                       ))
                "#,
                provider.as_str(),
                region.as_str()
            )
            .fetch_one(&mut ***tx)
            .await
        }
        .map_err(database("count the clusters in use"))?;

        u32::try_from(clusters)
            .map_err(|_| CoreError::InternalError(format!("invalid clusters in use: {clusters}")))
    }
}
