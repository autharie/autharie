use chrono::{DateTime, Utc};
use std::str::FromStr;
use uuid::Uuid;

use autharie_domain::{
    CoreError,
    deployments::DeploymentId,
    exit_surveys::{
        ExitComment, ExitReason, ExitScore, ExitSurvey, ExitSurveyId, ReasonCount,
        ports::ExitSurveyRepository,
    },
    organisation::OrganisationId,
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

struct ExitSurveyRow {
    id: Uuid,
    organisation_id: Uuid,
    deployment_id: Option<Uuid>,
    reason: String,
    score: Option<i16>,
    comment: Option<String>,
    created_at: DateTime<Utc>,
}

fn reason_of(code: &str) -> Result<ExitReason, CoreError> {
    ExitReason::from_str(code)
        .map_err(|_| CoreError::InternalError(format!("unknown exit survey reason '{code}'")))
}

impl ExitSurveyRow {
    fn into_survey(self) -> Result<ExitSurvey, CoreError> {
        let score = self
            .score
            .map(|score| ExitScore::try_from(i64::from(score)))
            .transpose()
            .map_err(|_| CoreError::InternalError("exit survey score out of range".to_string()))?;

        Ok(ExitSurvey {
            id: ExitSurveyId(self.id),
            organisation_id: OrganisationId(self.organisation_id),
            deployment_id: self.deployment_id.map(DeploymentId),
            reason: reason_of(&self.reason)?,
            score,
            comment: self.comment.map(ExitComment::from_stored),
            created_at: self.created_at,
        })
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = ExitSurvey, backend = Postgres)]
pub struct PostgresExitSurveyRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresExitSurveyRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl ExitSurveyRepository for PostgresExitSurveyRepository<'_> {
    async fn insert(&self, survey: &ExitSurvey) -> Result<(), CoreError> {
        {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                INSERT INTO exit_surveys
                    (id, organisation_id, deployment_id, reason, score, comment, created_at)
                VALUES ($1, $2, $3, $4, $5, $6, $7)
                "#,
                survey.id.0,
                survey.organisation_id.0,
                survey.deployment_id.map(|id| id.0),
                survey.reason.as_str(),
                survey.score.map(|score| i16::from(score.get())),
                survey.comment.as_ref().map(ExitComment::as_str),
                survey.created_at,
            )
            .execute(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to store the exit survey: {e}"),
        })?;

        Ok(())
    }

    async fn deployment_belongs_to(
        &self,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> Result<bool, CoreError> {
        let row = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                SELECT EXISTS (
                    SELECT 1 FROM deployments WHERE id = $1 AND organisation_id = $2
                ) AS "belongs!"
                "#,
                deployment_id.0,
                organisation_id.0,
            )
            .fetch_one(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to check the deployment of an exit survey: {e}"),
        })?;

        Ok(row.belongs)
    }

    async fn reason_counts(&self) -> Result<Vec<ReasonCount>, CoreError> {
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                SELECT reason, COUNT(*) AS "count!"
                FROM exit_surveys
                GROUP BY reason
                "#
            )
            .fetch_all(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to count the exit survey reasons: {e}"),
        })?;

        rows.into_iter()
            .map(|row| {
                Ok(ReasonCount {
                    reason: reason_of(&row.reason)?,
                    count: u64::try_from(row.count).unwrap_or(0),
                })
            })
            .collect()
    }

    async fn average_score(&self) -> Result<Option<f64>, CoreError> {
        let row = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(r#"SELECT AVG(score)::float8 AS average FROM exit_surveys"#)
                .fetch_one(&mut ***tx)
                .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to average the exit survey scores: {e}"),
        })?;

        Ok(row.average)
    }

    async fn recent(&self, limit: usize) -> Result<Vec<ExitSurvey>, CoreError> {
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                ExitSurveyRow,
                r#"
                SELECT id, organisation_id, deployment_id, reason, score, comment, created_at
                FROM exit_surveys
                ORDER BY created_at DESC, id DESC
                LIMIT $1
                "#,
                i64::try_from(limit).unwrap_or(i64::MAX),
            )
            .fetch_all(&mut ***tx)
            .await
        }
        .map_err(|e| CoreError::DatabaseError {
            message: format!("Failed to read the recent exit surveys: {e}"),
        })?;

        rows.into_iter().map(ExitSurveyRow::into_survey).collect()
    }
}
