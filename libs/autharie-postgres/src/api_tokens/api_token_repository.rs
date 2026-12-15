use autharie_domain::{
    CoreError,
    api_tokens::{
        ApiTokenCreator, ApiTokenId, ApiTokenView, NewApiToken, SecretHash, StoredApiToken,
        ports::ApiTokenRepository,
    },
    organisation::OrganisationId,
    role::RoleId,
    user::UserId,
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;
use chrono::{DateTime, Utc};
use uuid::Uuid;

struct ViewRow {
    id: Uuid,
    name: String,
    role_id: Uuid,
    role_name: String,
    creator_id: Uuid,
    creator_name: String,
    created_at: DateTime<Utc>,
    expires_at: Option<DateTime<Utc>>,
    last_used_at: Option<DateTime<Utc>>,
}

impl ViewRow {
    fn into_view(self) -> ApiTokenView {
        ApiTokenView {
            id: ApiTokenId(self.id),
            name: self.name,
            role_id: RoleId(self.role_id),
            role_name: self.role_name,
            created_by: ApiTokenCreator {
                id: self.creator_id,
                name: self.creator_name,
            },
            created_at: self.created_at,
            expires_at: self.expires_at,
            last_used_at: self.last_used_at,
        }
    }
}

fn db(what: &'static str) -> impl FnOnce(sqlx::Error) -> CoreError {
    move |error| CoreError::DatabaseError {
        message: format!("Failed to {what}: {error}"),
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = ApiToken, backend = Postgres)]
pub struct PostgresApiTokenRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresApiTokenRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl ApiTokenRepository for PostgresApiTokenRepository<'_> {
    async fn lock_organisation(&self, organisation_id: OrganisationId) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
            .bind(format!("org-api-tokens:{}", organisation_id.0))
            .execute(&mut ***tx)
            .await
            .map_err(db("serialise the API tokens of an organisation"))?;

        Ok(())
    }

    async fn count_unrevoked(&self, organisation_id: OrganisationId) -> Result<usize, CoreError> {
        let count = {
            let mut tx = self.tx.lock().await;
            sqlx::query_scalar!(
                r#"
                SELECT count(*) AS "count!"
                FROM api_tokens
                WHERE organisation_id = $1 AND revoked_at IS NULL
                "#,
                organisation_id.0,
            )
            .fetch_one(&mut ***tx)
            .await
            .map_err(db("count the API tokens of an organisation"))?
        };

        Ok(usize::try_from(count).unwrap_or(usize::MAX))
    }

    async fn name_in_use(
        &self,
        organisation_id: OrganisationId,
        name: &str,
    ) -> Result<bool, CoreError> {
        let exists = {
            let mut tx = self.tx.lock().await;
            sqlx::query_scalar!(
                r#"
                SELECT EXISTS (
                    SELECT 1 FROM api_tokens
                    WHERE organisation_id = $1 AND name = $2 AND revoked_at IS NULL
                ) AS "exists!"
                "#,
                organisation_id.0,
                name,
            )
            .fetch_one(&mut ***tx)
            .await
            .map_err(db("look an API token name up"))?
        };

        Ok(exists)
    }

    async fn insert(&self, token: &NewApiToken) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            r#"
            INSERT INTO api_tokens (
                id, organisation_id, name, role_id, created_by,
                secret_hash, created_at, expires_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            "#,
            token.id.0,
            token.organisation_id.0,
            token.name.as_str(),
            token.role_id.0,
            token.created_by.0,
            token.secret_hash.as_bytes(),
            token.created_at,
            token.expires_at,
        )
        .execute(&mut ***tx)
        .await
        .map_err(db("store an API token"))?;

        Ok(())
    }

    async fn list(&self, organisation_id: OrganisationId) -> Result<Vec<ApiTokenView>, CoreError> {
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                ViewRow,
                r#"
                SELECT t.id, t.name, t.role_id, r.name AS role_name,
                       u.id AS creator_id, u.name AS creator_name,
                       t.created_at, t.expires_at, t.last_used_at
                FROM api_tokens t
                JOIN roles r ON r.id = t.role_id
                JOIN users u ON u.id = t.created_by
                WHERE t.organisation_id = $1 AND t.revoked_at IS NULL
                ORDER BY t.created_at DESC, t.id DESC
                "#,
                organisation_id.0,
            )
            .fetch_all(&mut ***tx)
            .await
            .map_err(db("list the API tokens of an organisation"))?
        };

        Ok(rows.into_iter().map(ViewRow::into_view).collect())
    }

    async fn find_view(
        &self,
        organisation_id: OrganisationId,
        id: ApiTokenId,
    ) -> Result<Option<ApiTokenView>, CoreError> {
        let row = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                ViewRow,
                r#"
                SELECT t.id, t.name, t.role_id, r.name AS role_name,
                       u.id AS creator_id, u.name AS creator_name,
                       t.created_at, t.expires_at, t.last_used_at
                FROM api_tokens t
                JOIN roles r ON r.id = t.role_id
                JOIN users u ON u.id = t.created_by
                WHERE t.organisation_id = $1 AND t.id = $2 AND t.revoked_at IS NULL
                "#,
                organisation_id.0,
                id.0,
            )
            .fetch_optional(&mut ***tx)
            .await
            .map_err(db("read an API token"))?
        };

        Ok(row.map(ViewRow::into_view))
    }

    async fn revoke(
        &self,
        organisation_id: OrganisationId,
        id: ApiTokenId,
        now: DateTime<Utc>,
    ) -> Result<bool, CoreError> {
        let done = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                UPDATE api_tokens
                SET revoked_at = $3
                WHERE organisation_id = $1 AND id = $2 AND revoked_at IS NULL
                "#,
                organisation_id.0,
                id.0,
                now,
            )
            .execute(&mut ***tx)
            .await
            .map_err(db("revoke an API token"))?
        };

        Ok(done.rows_affected() == 1)
    }

    async fn find_by_hash(&self, hash: &SecretHash) -> Result<Option<StoredApiToken>, CoreError> {
        let row = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                SELECT t.id, t.organisation_id, t.name, t.role_id, t.created_by,
                       t.expires_at, t.revoked_at
                FROM api_tokens t
                JOIN organisations o ON o.id = t.organisation_id
                WHERE t.secret_hash = $1 AND o.deleted_at IS NULL
                "#,
                hash.as_bytes(),
            )
            .fetch_optional(&mut ***tx)
            .await
            .map_err(db("look an API token up"))?
        };

        Ok(row.map(|row| StoredApiToken {
            id: ApiTokenId(row.id),
            organisation_id: OrganisationId(row.organisation_id),
            name: row.name,
            role_id: RoleId(row.role_id),
            created_by: UserId(row.created_by),
            expires_at: row.expires_at,
            revoked_at: row.revoked_at,
        }))
    }

    async fn touch(&self, id: ApiTokenId, now: DateTime<Utc>) -> Result<bool, CoreError> {
        let done = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                UPDATE api_tokens
                SET last_used_at = $2::timestamptz
                WHERE id = $1
                  AND (last_used_at IS NULL OR last_used_at < $2::timestamptz - interval '1 minute')
                "#,
                id.0,
                now,
            )
            .execute(&mut ***tx)
            .await
            .map_err(db("record the use of an API token"))?
        };

        Ok(done.rows_affected() == 1)
    }
}
