use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    exit_surveys::{
        CreateExitSurveyCommand, ExitSurveyId, ExitSurveySummary, ports::ExitSurveyService,
        service::ExitSurveyServiceImpl,
    },
    organisation::OrganisationId,
};
use autharie_macros::transactional;

use crate::{
    AutharieService,
    infrastructure::role::permissions_in,
    policy::{AuthariePolicy, PlatformRightsPolicy},
};

impl ExitSurveyService for AutharieService {
    #[transactional(exit_survey)]
    async fn record_exit_survey(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        command: CreateExitSurveyCommand,
    ) -> Result<ExitSurveyId, CoreError> {
        ExitSurveyServiceImpl::new(
            exit_survey_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            PlatformRightsPolicy::new(),
        )
        .record(identity, organisation_id, command)
        .await
    }

    #[transactional(exit_survey)]
    async fn exit_survey_summary(
        &self,
        identity: Identity,
    ) -> Result<ExitSurveySummary, CoreError> {
        ExitSurveyServiceImpl::new(
            exit_survey_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            PlatformRightsPolicy::new(),
        )
        .summary(identity)
        .await
    }
}

#[cfg(test)]
mod tests {
    use autharie_auth::{Identity, User};
    use sqlx::postgres::PgPoolOptions;
    use uuid::Uuid;

    use super::*;

    fn unreachable_service() -> AutharieService {
        let pool = PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(50))
            .connect_lazy("postgres://user:pass@127.0.0.1:1/db")
            .expect("valid database url");

        AutharieService::new(pool)
    }

    fn identity() -> Identity {
        Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: "user".to_string(),
            username: "user".to_string(),
            email: None,
            name: None,
            roles: vec![],
        })
    }

    #[tokio::test]
    async fn recording_a_survey_maps_a_pool_error() {
        let result = unreachable_service()
            .record_exit_survey(
                identity(),
                OrganisationId(Uuid::nil()),
                CreateExitSurveyCommand {
                    deployment_id: None,
                    reason: "other".to_string(),
                    score: None,
                    comment: None,
                },
            )
            .await;

        assert!(matches!(result, Err(CoreError::DatabaseError { .. })));
    }

    #[tokio::test]
    async fn reading_the_summary_maps_a_pool_error() {
        let result = unreachable_service().exit_survey_summary(identity()).await;

        assert!(matches!(result, Err(CoreError::DatabaseError { .. })));
    }
}
