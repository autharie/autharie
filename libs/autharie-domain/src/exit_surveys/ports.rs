use std::future::Future;

use autharie_auth::Identity;

use crate::{
    CoreError,
    deployments::DeploymentId,
    exit_surveys::{
        CreateExitSurveyCommand, ExitSurvey, ExitSurveyId, ExitSurveySummary, ReasonCount,
    },
    organisation::OrganisationId,
};

#[cfg_attr(test, mockall::automock)]
pub trait ExitSurveyRepository: Send + Sync {
    fn insert(&self, survey: &ExitSurvey) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn deployment_belongs_to(
        &self,
        organisation_id: OrganisationId,
        deployment_id: DeploymentId,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn reason_counts(&self) -> impl Future<Output = Result<Vec<ReasonCount>, CoreError>> + Send;

    fn average_score(&self) -> impl Future<Output = Result<Option<f64>, CoreError>> + Send;

    fn recent(
        &self,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<ExitSurvey>, CoreError>> + Send;
}

pub trait ExitSurveyService: Send + Sync {
    fn record_exit_survey(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        command: CreateExitSurveyCommand,
    ) -> impl Future<Output = Result<ExitSurveyId, CoreError>> + Send;

    fn exit_survey_summary(
        &self,
        identity: Identity,
    ) -> impl Future<Output = Result<ExitSurveySummary, CoreError>> + Send;
}
