use autharie_domain::{
    CoreError,
    deployments::{DeploymentId, ports::DeploymentRepository},
};
use autharie_persistence::in_scratch_tx;
use autharie_postgres::deployments::PostgresDeploymentRepository;
use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

mod support;
use support::pool;

fn map_err(e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: e.to_string(),
    }
}

#[tokio::test]
async fn a_second_running_report_keeps_the_first_timestamp() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let repository = PostgresDeploymentRepository::new(&tx);
        let id = DeploymentId(Uuid::new_v4());
        let first = Utc::now() - Duration::days(2);
        let second = Utc::now();

        repository.record_first_run(&id, Some(first)).await?;
        repository.record_first_run(&id, Some(second)).await?;

        let mut guard = tx.lock().await;
        let rows: Vec<(DateTime<Utc>,)> = sqlx::query_as(
            "SELECT first_running_at FROM deployment_first_runs WHERE deployment_id = $1",
        )
        .bind(id.0)
        .fetch_all(&mut ***guard)
        .await
        .map_err(map_err)?;

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0.timestamp_micros(), first.timestamp_micros());
        Ok(())
    })
    .await;

    outcome.expect("the transaction ran");
}
