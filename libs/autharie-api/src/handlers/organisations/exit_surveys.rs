use autharie_auth::Identity;
use autharie_core::{
    deployments::DeploymentId,
    exit_surveys::{CreateExitSurveyCommand, ExitSurveyId, ports::ExitSurveyService},
    organisation::OrganisationId,
};
use axum::{Extension, Json, extract::State};
use axum_extra::routing::TypedPath;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/exit-surveys")]
pub struct ExitSurveysRoute {
    pub organisation_id: Uuid,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateExitSurveyRequest {
    pub deployment_id: Option<Uuid>,

    #[schema(value_type = autharie_core::exit_surveys::ExitReason)]
    pub reason: String,

    #[schema(minimum = 1, maximum = 5)]
    pub score: Option<i64>,

    #[schema(max_length = 1000)]
    pub comment: Option<String>,
}

impl From<CreateExitSurveyRequest> for CreateExitSurveyCommand {
    fn from(request: CreateExitSurveyRequest) -> Self {
        Self {
            deployment_id: request.deployment_id.map(DeploymentId),
            reason: request.reason,
            score: request.score,
            comment: request.comment,
        }
    }
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct CreatedExitSurvey {
    pub id: ExitSurveyId,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct CreateExitSurveyResponse {
    pub data: CreatedExitSurvey,
}

#[utoipa::path(
    post,
    path = "/{organisation_id}/exit-surveys",
    summary = "send the survey asked when a deployment is deleted",
    tag = "organisations",
    description = "Stored for platform staff, who read the reasons in aggregate. `reason` is one \
                   of project_finished, too_expensive, feature_missing, technical_problems, \
                   moving_away, other. `score` is 1 to 5. `comment` is trimmed, at most 1000 \
                   characters, with no control character other than a line break; an empty one \
                   is stored as none. `deployment_id`, when given, must be a deployment of this \
                   organisation, deleted or not. The caller must be allowed to delete \
                   deployments of the organisation.",
    params(ExitSurveysRoute),
    request_body = CreateExitSurveyRequest,
    responses(
        (status = 201, description = "The survey was stored", body = CreateExitSurveyResponse),
        (status = 400, description = "A field is outside its bounds, or the deployment is not one of this organisation; the message names the field", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not delete deployments of this organisation", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn create_exit_survey_handler(
    ExitSurveysRoute { organisation_id }: ExitSurveysRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(request): Json<CreateExitSurveyRequest>,
) -> Result<Response<CreateExitSurveyResponse>, ApiError> {
    let id = state
        .service
        .record_exit_survey(identity, OrganisationId(organisation_id), request.into())
        .await?;

    Ok(Response::Created(CreateExitSurveyResponse {
        data: CreatedExitSurvey { id },
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::test_helpers::{app_state, user_identity};

    fn request(body: serde_json::Value) -> Result<CreateExitSurveyRequest, serde_json::Error> {
        serde_json::from_value(body)
    }

    #[test]
    fn a_body_with_only_a_reason_is_accepted() {
        let command: CreateExitSurveyCommand =
            request(json!({ "reason": "other" })).unwrap().into();

        assert_eq!(command.reason, "other");
        assert_eq!(command.deployment_id, None);
        assert_eq!(command.score, None);
        assert_eq!(command.comment, None);
    }

    #[test]
    fn a_full_body_reaches_the_command_unchanged() {
        let deployment = Uuid::from_u128(9);
        let command: CreateExitSurveyCommand = request(json!({
            "deployment_id": deployment,
            "reason": "too_expensive",
            "score": 2,
            "comment": "dear",
        }))
        .unwrap()
        .into();

        assert_eq!(command.deployment_id, Some(DeploymentId(deployment)));
        assert_eq!(command.reason, "too_expensive");
        assert_eq!(command.score, Some(2));
        assert_eq!(command.comment.as_deref(), Some("dear"));
    }

    #[test]
    fn an_unknown_field_or_a_missing_reason_is_refused() {
        assert!(request(json!({ "reason": "other", "user": "x" })).is_err());
        assert!(request(json!({ "score": 3 })).is_err());
        assert!(request(json!({ "reason": "other", "deployment_id": "nope" })).is_err());
        assert!(request(json!({ "reason": "other", "score": "3" })).is_err());
    }

    #[test]
    fn the_answer_is_the_id_under_data() {
        let written = serde_json::to_value(CreateExitSurveyResponse {
            data: CreatedExitSurvey {
                id: ExitSurveyId(Uuid::from_u128(1)),
            },
        })
        .unwrap();

        assert_eq!(
            written,
            json!({ "data": { "id": "00000000-0000-0000-0000-000000000001" } })
        );
    }

    #[tokio::test]
    async fn create_exit_survey_maps_service_error() {
        let result = create_exit_survey_handler(
            ExitSurveysRoute {
                organisation_id: Uuid::nil(),
            },
            State(app_state()),
            Extension(user_identity("user-1")),
            Json(request(json!({ "reason": "other" })).unwrap()),
        )
        .await;

        assert!(matches!(result, Err(ApiError::InternalServerError { .. })));
    }
}
