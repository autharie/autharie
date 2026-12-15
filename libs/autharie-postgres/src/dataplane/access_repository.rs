use autharie_domain::{
    CoreError,
    dataplane::{
        access::{AllowedOrganisations, DataPlaneAccessRepository},
        value_objects::{DataPlaneId, Region},
    },
    organisation::OrganisationId,
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;
use uuid::Uuid;

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = DataPlaneAccess, backend = Postgres)]
pub struct PostgresDataPlaneAccessRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresDataPlaneAccessRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

fn failed(what: &'static str) -> impl FnOnce(sqlx::Error) -> CoreError {
    move |e| CoreError::DatabaseError {
        message: format!("{what}: {e}"),
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl DataPlaneAccessRepository for PostgresDataPlaneAccessRepository<'_> {
    async fn allowed(&self, dataplane_id: &DataPlaneId) -> Result<Vec<OrganisationId>, CoreError> {
        let mut tx = self.tx.lock().await;
        let rows = sqlx::query_scalar!(
            r#"
            SELECT organisation_id
            FROM data_plane_organisations
            WHERE data_plane_id = $1
            ORDER BY organisation_id
            "#,
            dataplane_id.0
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(failed("Failed to list the allowed organisations"))?;

        Ok(rows.into_iter().map(OrganisationId).collect())
    }

    async fn replace(
        &self,
        dataplane_id: &DataPlaneId,
        allowed: &AllowedOrganisations,
    ) -> Result<(), CoreError> {
        let ids: Vec<Uuid> = allowed.as_slice().iter().map(|id| id.0).collect();
        let mut tx = self.tx.lock().await;

        sqlx::query!(
            "DELETE FROM data_plane_organisations WHERE data_plane_id = $1",
            dataplane_id.0
        )
        .execute(&mut ***tx)
        .await
        .map_err(failed("Failed to clear the allowed organisations"))?;

        sqlx::query!(
            r#"
            INSERT INTO data_plane_organisations (data_plane_id, organisation_id)
            SELECT $1, UNNEST($2::uuid[])
            "#,
            dataplane_id.0,
            &ids
        )
        .execute(&mut ***tx)
        .await
        .map_err(failed("Failed to store the allowed organisations"))?;

        Ok(())
    }

    async fn hosted_outside(
        &self,
        dataplane_id: &DataPlaneId,
    ) -> Result<Vec<(OrganisationId, u32)>, CoreError> {
        let mut tx = self.tx.lock().await;
        let rows = sqlx::query!(
            r#"
            SELECT d.organisation_id AS "organisation_id!",
                   COUNT(*)::BIGINT AS "deployments!"
            FROM deployments d
            WHERE d.dataplane_id = $1
              AND d.deleted_at IS NULL
              AND EXISTS (SELECT 1 FROM data_plane_organisations a
                          WHERE a.data_plane_id = $1)
              AND NOT EXISTS (SELECT 1 FROM data_plane_organisations a
                              WHERE a.data_plane_id = $1
                                AND a.organisation_id = d.organisation_id)
            GROUP BY d.organisation_id
            ORDER BY d.organisation_id
            "#,
            dataplane_id.0
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(failed(
            "Failed to list the organisations hosted outside the list",
        ))?;

        rows.into_iter()
            .map(|row| {
                u32::try_from(row.deployments)
                    .map(|count| (OrganisationId(row.organisation_id), count))
                    .map_err(|_| {
                        CoreError::InternalError(format!(
                            "Invalid deployment count: {}",
                            row.deployments
                        ))
                    })
            })
            .collect()
    }

    async fn admits_any(
        &self,
        organisation_id: &OrganisationId,
        candidates: &[DataPlaneId],
        region: Option<&Region>,
    ) -> Result<bool, CoreError> {
        let candidates: Vec<Uuid> = candidates.iter().map(|id| id.0).collect();
        let region = region.map(Region::as_str);
        let mut tx = self.tx.lock().await;

        sqlx::query_scalar!(
            r#"
            SELECT EXISTS (
                SELECT 1
                FROM data_planes dp
                WHERE dp.mode = 'shared'
                  AND (cardinality($2::uuid[]) = 0 OR dp.id = ANY($2))
                  AND ($3::text IS NULL OR dp.region = $3)
                  AND (NOT EXISTS (SELECT 1 FROM data_plane_organisations a
                                   WHERE a.data_plane_id = dp.id)
                       OR EXISTS (SELECT 1 FROM data_plane_organisations a
                                  WHERE a.data_plane_id = dp.id
                                    AND a.organisation_id = $1))
            ) AS "admits!"
            "#,
            organisation_id.0,
            &candidates,
            region
        )
        .fetch_one(&mut ***tx)
        .await
        .map_err(failed("Failed to check the access of an organisation"))
    }
}
