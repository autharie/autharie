use chrono::{DateTime, Utc};

use autharie_domain::{
    CoreError,
    activity::{ActivityWindow, BucketValue, MetricKey, ports::ActivityRepository},
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

fn failure(what: &str, error: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: format!("Failed to read {what}: {error}"),
    }
}

fn bucket_values(rows: Vec<(i64, i64)>) -> Vec<BucketValue> {
    rows.into_iter()
        .map(|(index, value)| BucketValue { index, value })
        .collect()
}

const BUCKET_INDEX: &str =
    "floor(extract(epoch FROM ({at} - $1::timestamptz)) / $3::bigint)::bigint";

fn bucketed(at: &str) -> String {
    BUCKET_INDEX.replace("{at}", at)
}

fn usage_series(metric: &str) -> String {
    format!(
        "SELECT {index} AS bucket, COALESCE(SUM(value), 0)::bigint \
         FROM usage_metrics \
         WHERE metric = '{metric}' AND bucket_start >= $1 AND bucket_start < $2 \
         GROUP BY 1",
        index = bucketed("bucket_start"),
    )
}

fn usage_total(metric: &str) -> String {
    format!(
        "SELECT COALESCE(SUM(value), 0)::bigint FROM usage_metrics \
         WHERE metric = '{metric}' AND bucket_start >= $1 AND bucket_start < $2"
    )
}

fn event_series(at: &str, from_clause: &str) -> String {
    format!(
        "SELECT {index} AS bucket, COUNT(*)::bigint {from_clause} \
         AND {at} >= $1 AND {at} < $2 GROUP BY 1",
        index = bucketed(at),
    )
}

fn event_total(at: &str, from_clause: &str) -> String {
    format!("SELECT COUNT(*)::bigint {from_clause} AND {at} >= $1 AND {at} < $2")
}

const DEPLOYMENT_CREATIONS: &str = "FROM (SELECT deployment_id, MIN(starts_at) AS created_at \
     FROM billing_subscriptions GROUP BY deployment_id) creations WHERE TRUE";
const SUPPORT_TICKETS: &str = "FROM support_tickets WHERE TRUE";
const FAILED_PROVISIONS: &str = "FROM billing_subscriptions WHERE end_reason = 'build_failure'";
const STAFF_ACTIONS: &str = "FROM fleet_audit_log WHERE actor_type = 'operator'";

fn series_sql(key: MetricKey) -> String {
    match key {
        MetricKey::SignIns => usage_series("logins"),
        MetricKey::Requests => usage_series("requests"),
        MetricKey::ActiveUsers => format!(
            "SELECT bucket, SUM(value)::bigint FROM ( \
                 SELECT DISTINCT ON (deployment_id, {index}) \
                     {index} AS bucket, value \
                 FROM usage_metrics \
                 WHERE metric = 'active_users' AND bucket_start >= $1 AND bucket_start < $2 \
                 ORDER BY deployment_id, {index}, bucket_start DESC \
             ) latest GROUP BY bucket",
            index = bucketed("bucket_start"),
        ),
        MetricKey::DeploymentsCreated => event_series("created_at", DEPLOYMENT_CREATIONS),
        MetricKey::SupportTickets => event_series("created_at", SUPPORT_TICKETS),
        MetricKey::FailedProvisions => event_series("ends_at", FAILED_PROVISIONS),
        MetricKey::StaffActions => event_series("recorded_at", STAFF_ACTIONS),
    }
}

fn total_sql(key: MetricKey) -> String {
    match key {
        MetricKey::SignIns => usage_total("logins"),
        MetricKey::Requests => usage_total("requests"),
        MetricKey::ActiveUsers => "SELECT COALESCE(SUM(value), 0)::bigint FROM ( \
                 SELECT DISTINCT ON (deployment_id) value \
                 FROM usage_metrics \
                 WHERE metric = 'active_users' AND bucket_start >= $1 AND bucket_start < $2 \
                 ORDER BY deployment_id, bucket_start DESC \
             ) latest"
            .to_owned(),
        MetricKey::DeploymentsCreated => event_total("created_at", DEPLOYMENT_CREATIONS),
        MetricKey::SupportTickets => event_total("created_at", SUPPORT_TICKETS),
        MetricKey::FailedProvisions => event_total("ends_at", FAILED_PROVISIONS),
        MetricKey::StaffActions => event_total("recorded_at", STAFF_ACTIONS),
    }
}

const PROVISIONING_SECONDS: &str = "extract(epoch FROM (f.first_running_at - d.created_at))";

fn provisioning_series_sql() -> String {
    format!(
        "SELECT {index} AS bucket, \
                round(percentile_cont(0.5) WITHIN GROUP (ORDER BY {PROVISIONING_SECONDS}))::bigint \
         FROM deployment_first_runs f JOIN deployments d ON d.id = f.deployment_id \
         WHERE f.first_running_at >= $1 AND f.first_running_at < $2 GROUP BY 1",
        index = bucketed("f.first_running_at"),
    )
}

fn provisioning_median_sql() -> String {
    format!(
        "SELECT round(percentile_cont(0.5) WITHIN GROUP (ORDER BY {PROVISIONING_SECONDS}))::bigint \
         FROM deployment_first_runs f JOIN deployments d ON d.id = f.deployment_id \
         WHERE f.first_running_at >= $1 AND f.first_running_at < $2"
    )
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = Activity, backend = Postgres)]
pub struct PostgresActivityRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresActivityRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }

    async fn buckets(
        &self,
        sql: &str,
        window: ActivityWindow,
        what: &str,
    ) -> Result<Vec<BucketValue>, CoreError> {
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as::<_, (i64, i64)>(sql)
                .bind(window.from())
                .bind(window.to())
                .bind(window.bucket_seconds())
                .fetch_all(&mut ***tx)
                .await
        }
        .map_err(|e| failure(what, e))?;

        Ok(bucket_values(rows))
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl ActivityRepository for PostgresActivityRepository<'_> {
    async fn snapshot(&self) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut ***tx)
            .await
            .map(|_| ())
            .map_err(|e| failure("the activity snapshot", e))
    }

    async fn series(
        &self,
        key: MetricKey,
        window: ActivityWindow,
    ) -> Result<Vec<BucketValue>, CoreError> {
        self.buckets(&series_sql(key), window, "the activity series")
            .await
    }

    async fn total(
        &self,
        key: MetricKey,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<i64, CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query_scalar::<_, i64>(&total_sql(key))
            .bind(from)
            .bind(to)
            .fetch_one(&mut ***tx)
            .await
            .map_err(|e| failure("the activity total", e))
    }

    async fn provisioning_series(
        &self,
        window: ActivityWindow,
    ) -> Result<Vec<BucketValue>, CoreError> {
        self.buckets(
            &provisioning_series_sql(),
            window,
            "the provisioning series",
        )
        .await
    }

    async fn provisioning_median(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Option<i64>, CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query_scalar::<_, Option<i64>>(&provisioning_median_sql())
            .bind(from)
            .bind(to)
            .fetch_one(&mut ***tx)
            .await
            .map_err(|e| failure("the provisioning median", e))
    }
}
