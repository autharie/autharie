use autharie_auth::Identity;
use autharie_core::exit_surveys::{
    ExitReason, ExitScore, ExitSurvey, ExitSurveySummary, ReasonCount, ports::ExitSurveyService,
};
use axum::{Extension, extract::State};
use axum_extra::routing::TypedPath;
use chrono::{DateTime, Utc};
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath)]
#[typed_path("/platform/exit-surveys")]
pub struct ExitSurveysRoute;

#[derive(Serialize, ToSchema, PartialEq)]
pub struct RecentExitSurvey {
    pub id: Uuid,
    pub organisation_id: Uuid,
    pub reason: ExitReason,
    pub score: Option<ExitScore>,
    pub comment: Option<String>,
    pub created_at: DateTime<Utc>,
}

impl From<ExitSurvey> for RecentExitSurvey {
    fn from(survey: ExitSurvey) -> Self {
        Self {
            id: survey.id.0,
            organisation_id: survey.organisation_id.0,
            reason: survey.reason,
            score: survey.score,
            comment: survey
                .comment
                .as_ref()
                .map(|comment| comment.as_str().to_string()),
            created_at: survey.created_at,
        }
    }
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct ExitSurveySummaryView {
    pub total: u64,
    pub average_score: Option<f64>,
    pub reasons: Vec<ReasonCount>,
    pub recent: Vec<RecentExitSurvey>,
}

impl From<ExitSurveySummary> for ExitSurveySummaryView {
    fn from(summary: ExitSurveySummary) -> Self {
        Self {
            total: summary.total,
            average_score: summary.average_score,
            reasons: summary.reasons,
            recent: summary.recent.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct ExitSurveySummaryResponse {
    pub data: ExitSurveySummaryView,
}

#[utoipa::path(
    get,
    path = "/exit-surveys",
    summary = "read what customers say when they delete a deployment",
    tag = "platform",
    description = "The number of surveys, the mean score of those that carry one (null when \
                   none does), every reason with its count, zeros included, most counted first \
                   then by code, and the 20 newest surveys with their comment. Requires \
                   view_estate.",
    responses(
        (status = 200, description = "The aggregate", body = ExitSurveySummaryResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller does not hold view_estate", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn exit_survey_summary_handler(
    _: ExitSurveysRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<ExitSurveySummaryResponse>, ApiError> {
    let summary = state.service.exit_survey_summary(identity).await?;

    Ok(Response::OK(ExitSurveySummaryResponse {
        data: summary.into(),
    }))
}

#[cfg(test)]
mod tests {
    use autharie_core::{
        exit_surveys::{ExitComment, ExitSurveyId},
        organisation::OrganisationId,
    };
    use serde_json::json;

    use super::*;
    use crate::test_helpers::{app_state, user_identity};

    fn at() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-08T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn survey(comment: Option<&str>, score: Option<i64>) -> ExitSurvey {
        ExitSurvey {
            id: ExitSurveyId(Uuid::from_u128(1)),
            organisation_id: OrganisationId(Uuid::from_u128(2)),
            deployment_id: Some(autharie_core::deployments::DeploymentId(Uuid::from_u128(3))),
            reason: ExitReason::TooExpensive,
            score: score.map(|score| ExitScore::try_from(score).unwrap()),
            comment: comment.map(|comment| ExitComment::parse(comment).unwrap().unwrap()),
            created_at: at(),
        }
    }

    #[test]
    fn the_summary_is_written_as_the_console_reads_it() {
        let written = serde_json::to_value(ExitSurveySummaryResponse {
            data: ExitSurveySummary::assemble(
                &[ReasonCount {
                    reason: ExitReason::TooExpensive,
                    count: 1,
                }],
                Some(2.0),
                vec![survey(Some("dear"), Some(2)), survey(None, None)],
            )
            .into(),
        })
        .unwrap();

        assert_eq!(written["data"]["total"], 1);
        assert_eq!(written["data"]["average_score"], 2.0);
        assert_eq!(
            written["data"]["reasons"][0],
            json!({ "reason": "too_expensive", "count": 1 })
        );
        assert_eq!(written["data"]["reasons"].as_array().unwrap().len(), 6);
        assert_eq!(
            written["data"]["recent"][0],
            json!({
                "id": "00000000-0000-0000-0000-000000000001",
                "organisation_id": "00000000-0000-0000-0000-000000000002",
                "reason": "too_expensive",
                "score": 2,
                "comment": "dear",
                "created_at": "2026-12-08T10:00:00Z",
            })
        );
        assert_eq!(written["data"]["recent"][1]["score"], json!(null));
        assert_eq!(written["data"]["recent"][1]["comment"], json!(null));
    }

    #[test]
    fn an_empty_aggregate_has_a_null_average() {
        let written = serde_json::to_value(ExitSurveySummaryView::from(
            ExitSurveySummary::assemble(&[], None, vec![]),
        ))
        .unwrap();

        assert_eq!(written["total"], 0);
        assert_eq!(written["average_score"], json!(null));
        assert_eq!(written["recent"], json!([]));
    }

    #[tokio::test]
    async fn exit_survey_summary_maps_service_error() {
        let result = exit_survey_summary_handler(
            ExitSurveysRoute,
            State(app_state()),
            Extension(user_identity("operator-1")),
        )
        .await;

        assert!(matches!(result, Err(ApiError::InternalServerError { .. })));
    }
}
