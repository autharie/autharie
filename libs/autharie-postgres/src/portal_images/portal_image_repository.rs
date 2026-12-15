use autharie_domain::{
    CoreError,
    deployments::DeploymentId,
    portal_images::{
        PortalImage, PortalImageFormat, PortalImageId, PortalImageKey, ports::PortalImageRepository,
    },
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;
use chrono::{DateTime, Utc};
use uuid::Uuid;

type PortalImageRow = (Uuid, Uuid, String, String, i64, DateTime<Utc>);

fn into_image(row: PortalImageRow) -> Result<PortalImage, CoreError> {
    let (id, deployment_id, object_key, content_type, size_bytes, created_at) = row;
    let format = PortalImageFormat::from_content_type(&content_type).ok_or_else(|| {
        CoreError::InternalError(format!("unknown portal image type '{content_type}'"))
    })?;

    Ok(PortalImage {
        id: PortalImageId(id),
        deployment_id: DeploymentId(deployment_id),
        key: PortalImageKey::from_stored(object_key),
        format,
        size_bytes: usize::try_from(size_bytes).unwrap_or_default(),
        created_at,
    })
}

fn db(what: &'static str) -> impl FnOnce(sqlx::Error) -> CoreError {
    move |error| CoreError::DatabaseError {
        message: format!("Failed to {what}: {error}"),
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = PortalImage, backend = Postgres)]
pub struct PostgresPortalImageRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresPortalImageRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl PortalImageRepository for PostgresPortalImageRepository<'_> {
    async fn list(&self, deployment_id: DeploymentId) -> Result<Vec<PortalImage>, CoreError> {
        let rows: Vec<PortalImageRow> = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as(
                r#"
                SELECT id, deployment_id, object_key, content_type, size_bytes, created_at
                FROM deployment_portal_images
                WHERE deployment_id = $1
                ORDER BY created_at DESC, id DESC
                "#,
            )
            .bind(deployment_id.0)
            .fetch_all(&mut ***tx)
            .await
            .map_err(db("list the portal images"))?
        };

        rows.into_iter().map(into_image).collect()
    }

    async fn count_for_insert(&self, deployment_id: DeploymentId) -> Result<usize, CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("deployment_portal_images:{}", deployment_id.0))
            .execute(&mut ***tx)
            .await
            .map_err(db("lock the portal images of the deployment"))?;

        let (count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM deployment_portal_images WHERE deployment_id = $1",
        )
        .bind(deployment_id.0)
        .fetch_one(&mut ***tx)
        .await
        .map_err(db("count the portal images"))?;

        Ok(usize::try_from(count).unwrap_or(usize::MAX))
    }

    async fn insert(&self, image: &PortalImage) -> Result<(), CoreError> {
        let size_bytes = i64::try_from(image.size_bytes).unwrap_or(i64::MAX);
        let mut tx = self.tx.lock().await;
        sqlx::query(
            r#"
            INSERT INTO deployment_portal_images
                (id, deployment_id, object_key, content_type, size_bytes, created_at)
            VALUES ($1, $2, $3, $4, $5, $6)
            "#,
        )
        .bind(image.id.0)
        .bind(image.deployment_id.0)
        .bind(image.key.as_str())
        .bind(image.format.content_type())
        .bind(size_bytes)
        .bind(image.created_at)
        .execute(&mut ***tx)
        .await
        .map_err(db("store the portal image"))?;

        Ok(())
    }

    async fn delete(
        &self,
        deployment_id: DeploymentId,
        id: PortalImageId,
    ) -> Result<Option<PortalImageKey>, CoreError> {
        let mut tx = self.tx.lock().await;
        let row: Option<(String,)> = sqlx::query_as(
            r#"
            DELETE FROM deployment_portal_images
            WHERE id = $1 AND deployment_id = $2
            RETURNING object_key
            "#,
        )
        .bind(id.0)
        .bind(deployment_id.0)
        .fetch_optional(&mut ***tx)
        .await
        .map_err(db("delete the portal image"))?;

        Ok(row.map(|(key,)| PortalImageKey::from_stored(key)))
    }
}
