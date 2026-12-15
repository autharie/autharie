use autharie_domain::{
    CoreError,
    auth_pages::{
        AuthPage, PAGE_TYPES, PageDocument, PageType, PageVersion, ports::AuthPageRepository,
    },
    deployments::DeploymentId,
    themes::ThemeRealm,
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;
use chrono::{DateTime, Utc};

struct AuthPageRow {
    page_type: String,
    document: serde_json::Value,
    version: i64,
    updated_at: DateTime<Utc>,
}

impl AuthPageRow {
    fn into_page(self) -> Result<AuthPage, CoreError> {
        let page_type = PAGE_TYPES
            .into_iter()
            .find(|page_type| page_type.as_str() == self.page_type)
            .ok_or_else(|| {
                CoreError::InternalError(format!("unknown page type '{}'", self.page_type))
            })?;

        Ok(AuthPage {
            page_type,
            document: self.document,
            version: PageVersion::from_stored(self.version),
            updated_at: self.updated_at,
        })
    }
}

fn db(what: &'static str) -> impl FnOnce(sqlx::Error) -> CoreError {
    move |error| CoreError::DatabaseError {
        message: format!("Failed to {what}: {error}"),
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = AuthPage, backend = Postgres)]
pub struct PostgresAuthPageRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresAuthPageRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl AuthPageRepository for PostgresAuthPageRepository<'_> {
    async fn list(
        &self,
        deployment_id: DeploymentId,
        realm: &ThemeRealm,
    ) -> Result<Vec<AuthPage>, CoreError> {
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                AuthPageRow,
                r#"
                SELECT page_type, document, version, updated_at
                FROM auth_pages
                WHERE deployment_id = $1 AND realm = $2
                ORDER BY page_type ASC
                "#,
                deployment_id.0,
                realm.as_str(),
            )
            .fetch_all(&mut ***tx)
            .await
            .map_err(db("list the authentication pages"))?
        };

        rows.into_iter().map(AuthPageRow::into_page).collect()
    }

    async fn create(
        &self,
        deployment_id: DeploymentId,
        realm: &ThemeRealm,
        page_type: PageType,
        document: &PageDocument,
        now: DateTime<Utc>,
    ) -> Result<Option<AuthPage>, CoreError> {
        let row = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                AuthPageRow,
                r#"
                INSERT INTO auth_pages (deployment_id, realm, page_type, document, version, updated_at)
                VALUES ($1, $2, $3, $4, 1, $5)
                ON CONFLICT (deployment_id, realm, page_type) DO NOTHING
                RETURNING page_type, document, version, updated_at
                "#,
                deployment_id.0,
                realm.as_str(),
                page_type.as_str(),
                document.to_value(),
                now,
            )
            .fetch_optional(&mut ***tx)
            .await
            .map_err(db("store the authentication page"))?
        };

        row.map(AuthPageRow::into_page).transpose()
    }

    async fn replace(
        &self,
        deployment_id: DeploymentId,
        realm: &ThemeRealm,
        page_type: PageType,
        document: &PageDocument,
        expected: PageVersion,
        now: DateTime<Utc>,
    ) -> Result<Option<AuthPage>, CoreError> {
        let row = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                AuthPageRow,
                r#"
                UPDATE auth_pages
                SET document = $4, version = version + 1, updated_at = $6
                WHERE deployment_id = $1 AND realm = $2 AND page_type = $3 AND version = $5
                RETURNING page_type, document, version, updated_at
                "#,
                deployment_id.0,
                realm.as_str(),
                page_type.as_str(),
                document.to_value(),
                expected.get(),
                now,
            )
            .fetch_optional(&mut ***tx)
            .await
            .map_err(db("store the authentication page"))?
        };

        row.map(AuthPageRow::into_page).transpose()
    }

    async fn delete(
        &self,
        deployment_id: DeploymentId,
        realm: &ThemeRealm,
        page_type: PageType,
    ) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;
        let deleted = sqlx::query!(
            "DELETE FROM auth_pages WHERE deployment_id = $1 AND realm = $2 AND page_type = $3",
            deployment_id.0,
            realm.as_str(),
            page_type.as_str(),
        )
        .execute(&mut ***tx)
        .await
        .map_err(db("delete the authentication page"))?;

        Ok(deleted.rows_affected() > 0)
    }
}
