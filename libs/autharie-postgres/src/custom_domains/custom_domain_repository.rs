use chrono::{DateTime, Utc};
use std::str::FromStr;
use uuid::Uuid;

use autharie_domain::{
    CoreError,
    custom_domains::{
        CustomDomain, CustomDomainError, CustomDomainId, DomainName, DomainStatus,
        VerificationToken, ports::CustomDomainRepository,
    },
    deployments::DeploymentId,
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

const NAME_INDEX: &str = "idx_custom_domains_name";

struct CustomDomainRow {
    id: Uuid,
    deployment_id: Uuid,
    name: String,
    token: String,
    status: String,
    last_checked_at: Option<DateTime<Utc>>,
    last_error: Option<String>,
    verified_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

impl CustomDomainRow {
    fn into_domain(self) -> Result<CustomDomain, CoreError> {
        let status = DomainStatus::from_str(self.status.as_str()).map_err(|_| {
            CoreError::InternalError(format!("unknown custom domain status '{}'", self.status))
        })?;

        Ok(CustomDomain {
            id: CustomDomainId(self.id),
            deployment_id: DeploymentId(self.deployment_id),
            name: DomainName::from_stored(self.name),
            token: VerificationToken::from_stored(self.token),
            status,
            last_checked_at: self.last_checked_at,
            last_error: self.last_error,
            verified_at: self.verified_at,
            created_at: self.created_at,
        })
    }
}

fn db(what: &'static str) -> impl FnOnce(sqlx::Error) -> CoreError {
    move |error| CoreError::DatabaseError {
        message: format!("Failed to {what}: {error}"),
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = CustomDomain, backend = Postgres)]
pub struct PostgresCustomDomainRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresCustomDomainRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl CustomDomainRepository for PostgresCustomDomainRepository<'_> {
    async fn insert(&self, domain: &CustomDomain) -> Result<(), CoreError> {
        let inserted = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                INSERT INTO custom_domains
                    (id, deployment_id, name, token, status, last_checked_at, last_error,
                     verified_at, created_at)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                "#,
                domain.id.0,
                domain.deployment_id.0,
                domain.name.as_str(),
                domain.token.as_str(),
                domain.status.as_str(),
                domain.last_checked_at,
                domain.last_error,
                domain.verified_at,
                domain.created_at,
            )
            .execute(&mut ***tx)
            .await
        };

        match inserted {
            Ok(_) => Ok(()),
            Err(sqlx::Error::Database(refusal)) if refusal.constraint() == Some(NAME_INDEX) => {
                Err(CustomDomainError::NameTaken {
                    name: domain.name.to_string(),
                }
                .into())
            }
            Err(error) => Err(db("store the custom domain")(error)),
        }
    }

    async fn list(&self, deployment_id: DeploymentId) -> Result<Vec<CustomDomain>, CoreError> {
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                CustomDomainRow,
                r#"
                SELECT id, deployment_id, name, token, status, last_checked_at, last_error,
                       verified_at, created_at
                FROM custom_domains
                WHERE deployment_id = $1
                ORDER BY created_at ASC, id ASC
                "#,
                deployment_id.0,
            )
            .fetch_all(&mut ***tx)
            .await
        }
        .map_err(db("list the custom domains"))?;

        rows.into_iter().map(CustomDomainRow::into_domain).collect()
    }

    async fn count_for_insert(&self, deployment_id: DeploymentId) -> Result<usize, CoreError> {
        let row = {
            let mut tx = self.tx.lock().await;
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                .bind(format!("custom_domains:{}", deployment_id.0))
                .execute(&mut ***tx)
                .await
                .map_err(db("lock the custom domains of the deployment"))?;

            sqlx::query!(
                r#"SELECT COUNT(*) AS "count!" FROM custom_domains WHERE deployment_id = $1"#,
                deployment_id.0,
            )
            .fetch_one(&mut ***tx)
            .await
        }
        .map_err(db("count the custom domains"))?;

        Ok(usize::try_from(row.count).unwrap_or(usize::MAX))
    }

    async fn name_taken(&self, name: &DomainName) -> Result<bool, CoreError> {
        let row = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"SELECT EXISTS (SELECT 1 FROM custom_domains WHERE name = $1) AS "taken!""#,
                name.as_str(),
            )
            .fetch_one(&mut ***tx)
            .await
        }
        .map_err(db("look a custom domain name up"))?;

        Ok(row.taken)
    }

    async fn find_for_update(
        &self,
        deployment_id: DeploymentId,
        id: CustomDomainId,
    ) -> Result<Option<CustomDomain>, CoreError> {
        let row = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                CustomDomainRow,
                r#"
                SELECT id, deployment_id, name, token, status, last_checked_at, last_error,
                       verified_at, created_at
                FROM custom_domains
                WHERE id = $1 AND deployment_id = $2
                FOR UPDATE
                "#,
                id.0,
                deployment_id.0,
            )
            .fetch_optional(&mut ***tx)
            .await
        }
        .map_err(db("read the custom domain"))?;

        row.map(CustomDomainRow::into_domain).transpose()
    }

    async fn save_check(&self, domain: &CustomDomain) -> Result<(), CoreError> {
        {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                UPDATE custom_domains
                SET status = $2,
                    last_checked_at = $3,
                    last_error = $4,
                    verified_at = $5
                WHERE id = $1
                "#,
                domain.id.0,
                domain.status.as_str(),
                domain.last_checked_at,
                domain.last_error,
                domain.verified_at,
            )
            .execute(&mut ***tx)
            .await
        }
        .map_err(db("record the check of the custom domain"))?;

        Ok(())
    }

    async fn delete(
        &self,
        deployment_id: DeploymentId,
        id: CustomDomainId,
    ) -> Result<bool, CoreError> {
        let removed = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                "DELETE FROM custom_domains WHERE id = $1 AND deployment_id = $2",
                id.0,
                deployment_id.0,
            )
            .execute(&mut ***tx)
            .await
        }
        .map_err(db("remove the custom domain"))?;

        Ok(removed.rows_affected() > 0)
    }
}
