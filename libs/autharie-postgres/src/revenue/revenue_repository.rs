use std::str::FromStr;

use chrono::{DateTime, Utc};

use autharie_domain::{
    CoreError,
    billing::{EndReason, StatementStatus},
    organisation::OrganisationId,
    revenue::{
        FailedPayment, Figures, OfferRevenue, OrganisationStatement, OrganisationSubscription,
        SubscriptionRow, ports::RevenueRepository,
    },
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

fn count(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn failure(what: &str, error: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: format!("Failed to read {what}: {error}"),
    }
}

fn unreadable(what: &str, error: impl std::fmt::Display) -> CoreError {
    CoreError::DatabaseError {
        message: format!("Failed to read {what}: {error}"),
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = Revenue, backend = Postgres)]
pub struct PostgresRevenueRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresRevenueRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl RevenueRepository for PostgresRevenueRepository<'_> {
    async fn snapshot(&self) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut ***tx)
            .await
            .map(|_| ())
            .map_err(|e| failure("the revenue snapshot", e))
    }

    async fn figures_at(&self, at: DateTime<Utc>) -> Result<Figures, CoreError> {
        let row = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                SELECT
                    COALESCE(SUM(s.monthly_price_minor), 0)::bigint AS "mrr!",
                    COUNT(DISTINCT s.organisation_id) AS "customers!"
                FROM billing_subscriptions s
                WHERE s.monthly_price_minor > 0 AND s.validity @> $1::timestamptz
                  AND EXISTS (SELECT 1 FROM deployment_first_runs r WHERE r.deployment_id = s.deployment_id)
                "#,
                at,
            )
            .fetch_one(&mut ***tx)
            .await
        }
        .map_err(|e| failure("the revenue figures", e))?;

        Ok(Figures {
            mrr_minor: row.mrr,
            customers: count(row.customers),
        })
    }

    async fn offers_at(&self, at: DateTime<Utc>) -> Result<Vec<OfferRevenue>, CoreError> {
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                SELECT
                    t.code AS tier_code,
                    t.name,
                    t.offer,
                    t.monthly_price_minor,
                    COUNT(s.id) AS "subscriptions!",
                    COUNT(DISTINCT s.organisation_id) AS "customers!",
                    COALESCE(SUM(s.monthly_price_minor), 0)::bigint AS "mrr!"
                FROM billing_tiers t
                LEFT JOIN billing_subscriptions s
                    ON s.tier_code = t.code
                    AND s.monthly_price_minor > 0
                    AND s.validity @> $1::timestamptz
                    AND EXISTS (SELECT 1 FROM deployment_first_runs r WHERE r.deployment_id = s.deployment_id)
                GROUP BY t.code, t.name, t.offer, t.monthly_price_minor, t.availability
                HAVING COUNT(s.id) > 0 OR t.availability = 'available'
                "#,
                at,
            )
            .fetch_all(&mut ***tx)
            .await
        }
        .map_err(|e| failure("the revenue per offer", e))?;

        Ok(rows
            .into_iter()
            .map(|row| OfferRevenue {
                tier_code: row.tier_code,
                name: row.name,
                offer: row.offer,
                monthly_price_minor: row.monthly_price_minor,
                subscriptions: count(row.subscriptions),
                customers: count(row.customers),
                mrr_minor: row.mrr,
            })
            .collect())
    }

    async fn figures_over(&self, instants: &[DateTime<Utc>]) -> Result<Vec<Figures>, CoreError> {
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                SELECT
                    COALESCE(SUM(s.monthly_price_minor), 0)::bigint AS "mrr!",
                    COUNT(DISTINCT s.organisation_id) AS "customers!"
                FROM unnest($1::timestamptz[]) WITH ORDINALITY AS t(at, position)
                LEFT JOIN billing_subscriptions s
                    ON s.monthly_price_minor > 0 AND s.validity @> t.at
                    AND EXISTS (SELECT 1 FROM deployment_first_runs r WHERE r.deployment_id = s.deployment_id)
                GROUP BY t.position
                ORDER BY t.position
                "#,
                instants,
            )
            .fetch_all(&mut ***tx)
            .await
        }
        .map_err(|e| failure("the revenue series", e))?;

        Ok(rows
            .into_iter()
            .map(|row| Figures {
                mrr_minor: row.mrr,
                customers: count(row.customers),
            })
            .collect())
    }

    async fn subscriptions_around(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<SubscriptionRow>, CoreError> {
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                SELECT
                    s.deployment_id,
                    s.organisation_id,
                    COALESCE(o.name, '') AS "organisation_name!",
                    s.tier_code,
                    t.name AS tier_name,
                    s.monthly_price_minor,
                    s.starts_at,
                    s.ends_at
                FROM billing_subscriptions s
                JOIN billing_tiers t ON t.code = s.tier_code
                LEFT JOIN organisations o ON o.id = s.organisation_id AND o.deleted_at IS NULL
                WHERE s.monthly_price_minor > 0
                  AND EXISTS (SELECT 1 FROM deployment_first_runs r WHERE r.deployment_id = s.deployment_id)
                  AND s.deployment_id IN (
                    SELECT w.deployment_id
                    FROM billing_subscriptions w
                    WHERE w.monthly_price_minor > 0
                      AND ((w.starts_at > $1 AND w.starts_at <= $2)
                        OR (w.ends_at > $1 AND w.ends_at <= $2))
                  )
                "#,
                from,
                to,
            )
            .fetch_all(&mut ***tx)
            .await
        }
        .map_err(|e| failure("the subscription movements", e))?;

        Ok(rows
            .into_iter()
            .map(|row| SubscriptionRow {
                deployment_id: row.deployment_id,
                organisation_id: OrganisationId(row.organisation_id),
                organisation_name: row.organisation_name,
                tier_code: row.tier_code,
                tier_name: row.tier_name,
                monthly_price_minor: row.monthly_price_minor,
                starts_at: row.starts_at,
                ends_at: row.ends_at,
            })
            .collect())
    }

    async fn failed_payments(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<FailedPayment>, CoreError> {
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                SELECT
                    b.organisation_id,
                    COALESCE(o.name, '') AS "organisation_name!",
                    b.total_minor,
                    b.updated_at
                FROM billing_statements b
                LEFT JOIN organisations o ON o.id = b.organisation_id AND o.deleted_at IS NULL
                WHERE b.status = 'payment_failed'
                  AND b.updated_at > $1 AND b.updated_at <= $2
                ORDER BY b.updated_at DESC, b.id
                LIMIT $3
                "#,
                from,
                to,
                i64::try_from(limit).unwrap_or(i64::MAX),
            )
            .fetch_all(&mut ***tx)
            .await
        }
        .map_err(|e| failure("the failed payments", e))?;

        Ok(rows
            .into_iter()
            .map(|row| FailedPayment {
                organisation_id: OrganisationId(row.organisation_id),
                organisation_name: row.organisation_name,
                total_minor: row.total_minor,
                at: row.updated_at,
            })
            .collect())
    }

    async fn organisation_exists(&self, organisation: OrganisationId) -> Result<bool, CoreError> {
        let row = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"SELECT EXISTS (SELECT 1 FROM organisations WHERE id = $1) AS "found!""#,
                organisation.0,
            )
            .fetch_one(&mut ***tx)
            .await
        }
        .map_err(|e| failure("the organisation", e))?;

        Ok(row.found)
    }

    async fn organisation_statements(
        &self,
        organisation: OrganisationId,
    ) -> Result<Vec<OrganisationStatement>, CoreError> {
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                SELECT period, status, total_minor, hosted_invoice_url, updated_at
                FROM billing_statements
                WHERE organisation_id = $1
                ORDER BY period DESC
                "#,
                organisation.0,
            )
            .fetch_all(&mut ***tx)
            .await
        }
        .map_err(|e| failure("the organisation statements", e))?;

        rows.into_iter()
            .map(|row| {
                Ok(OrganisationStatement {
                    period: row.period,
                    status: StatementStatus::from_str(&row.status)
                        .map_err(|e| unreadable("a statement status", e))?,
                    total_minor: row.total_minor,
                    hosted_invoice_url: row.hosted_invoice_url,
                    updated_at: row.updated_at,
                })
            })
            .collect()
    }

    async fn organisation_subscriptions(
        &self,
        organisation: OrganisationId,
    ) -> Result<Vec<OrganisationSubscription>, CoreError> {
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                SELECT
                    s.deployment_id,
                    d.name AS "deployment_name?",
                    s.tier_code,
                    t.name AS tier_name,
                    s.monthly_price_minor,
                    s.starts_at,
                    s.ends_at,
                    s.end_reason,
                    EXISTS (
                        SELECT 1 FROM deployment_first_runs f WHERE f.deployment_id = s.deployment_id
                    ) AS "ran!"
                FROM billing_subscriptions s
                JOIN billing_tiers t ON t.code = s.tier_code
                LEFT JOIN deployments d ON d.id = s.deployment_id
                WHERE s.organisation_id = $1 AND s.monthly_price_minor > 0
                ORDER BY s.starts_at DESC, s.id
                "#,
                organisation.0,
            )
            .fetch_all(&mut ***tx)
            .await
        }
        .map_err(|e| failure("the organisation subscriptions", e))?;

        rows.into_iter()
            .map(|row| {
                Ok(OrganisationSubscription {
                    deployment_id: row.deployment_id,
                    deployment_name: row.deployment_name,
                    tier_code: row.tier_code,
                    tier_name: row.tier_name,
                    monthly_price_minor: row.monthly_price_minor,
                    starts_at: row.starts_at,
                    ends_at: row.ends_at,
                    end_reason: row
                        .end_reason
                        .as_deref()
                        .map(EndReason::from_str)
                        .transpose()
                        .map_err(|e| unreadable("a subscription end reason", e))?,
                    ran: row.ran,
                })
            })
            .collect()
    }
}
