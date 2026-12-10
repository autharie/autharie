use autharie_auth::Identity;
use chrono::Utc;

use crate::{
    CoreError,
    deployments::ports::DeploymentPolicy,
    exit_surveys::{
        CreateExitSurveyCommand, ExitSurvey, ExitSurveyError, ExitSurveyId, ExitSurveySummary,
        RECENT_SURVEYS, ports::ExitSurveyRepository,
    },
    generate_uuid_v7,
    organisation::OrganisationId,
    platform::{PlatformRight, ports::PlatformPolicy},
};

pub struct ExitSurveyServiceImpl<R, D, P>
where
    R: ExitSurveyRepository,
    D: DeploymentPolicy,
    P: PlatformPolicy,
{
    surveys: R,
    deployments: D,
    platform: P,
}

impl<R, D, P> ExitSurveyServiceImpl<R, D, P>
where
    R: ExitSurveyRepository,
    D: DeploymentPolicy,
    P: PlatformPolicy,
{
    pub fn new(surveys: R, deployments: D, platform: P) -> Self {
        Self {
            surveys,
            deployments,
            platform,
        }
    }

    pub async fn record(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        command: CreateExitSurveyCommand,
    ) -> Result<ExitSurveyId, CoreError> {
        self.deployments
            .can_delete_deployments(identity, organisation_id)
            .await?;

        let survey = ExitSurvey::record(
            ExitSurveyId(generate_uuid_v7()),
            organisation_id,
            &command,
            Utc::now(),
        )?;

        if let Some(deployment_id) = survey.deployment_id
            && !self
                .surveys
                .deployment_belongs_to(organisation_id, deployment_id)
                .await?
        {
            return Err(ExitSurveyError::invalid(
                "deployment_id",
                "must be a deployment of this organisation",
            )
            .into());
        }

        self.surveys.insert(&survey).await?;

        Ok(survey.id)
    }

    pub async fn summary(&self, identity: Identity) -> Result<ExitSurveySummary, CoreError> {
        self.platform
            .require(identity, PlatformRight::ViewEstate)
            .await?;

        let counts = self.surveys.reason_counts().await?;
        let average = self.surveys.average_score().await?;
        let recent = self.surveys.recent(RECENT_SURVEYS).await?;

        Ok(ExitSurveySummary::assemble(&counts, average, recent))
    }
}

#[cfg(test)]
mod tests {
    use autharie_auth::User;
    use uuid::Uuid;

    use super::*;
    use crate::{
        deployments::DeploymentId,
        exit_surveys::{ExitReason, ReasonCount, ports::MockExitSurveyRepository},
        platform::PlatformRights,
    };

    struct Rights {
        may_delete: bool,
        staff: bool,
    }

    impl DeploymentPolicy for Rights {
        async fn can_view_deployments(
            &self,
            _: Identity,
            _: OrganisationId,
        ) -> Result<(), CoreError> {
            Ok(())
        }

        async fn can_create_deployments(
            &self,
            _: Identity,
            _: OrganisationId,
        ) -> Result<(), CoreError> {
            Ok(())
        }

        async fn can_manage_deployments(
            &self,
            _: Identity,
            _: OrganisationId,
        ) -> Result<(), CoreError> {
            Ok(())
        }

        async fn can_delete_deployments(
            &self,
            _: Identity,
            _: OrganisationId,
        ) -> Result<(), CoreError> {
            if self.may_delete {
                Ok(())
            } else {
                Err(CoreError::PermissionDenied {
                    reason: "insufficient permissions".to_string(),
                })
            }
        }
    }

    impl PlatformPolicy for Rights {
        async fn require(&self, _: Identity, right: PlatformRight) -> Result<(), CoreError> {
            if self.staff && right == PlatformRight::ViewEstate {
                Ok(())
            } else {
                Err(CoreError::MissingPlatformRight {
                    right: right.to_string(),
                })
            }
        }

        async fn rights_of(&self, _: Identity) -> Result<PlatformRights, CoreError> {
            Ok(PlatformRights::default())
        }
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

    fn member() -> Rights {
        Rights {
            may_delete: true,
            staff: false,
        }
    }

    fn command(deployment_id: Option<DeploymentId>) -> CreateExitSurveyCommand {
        CreateExitSurveyCommand {
            deployment_id,
            reason: "too_expensive".to_string(),
            score: Some(2),
            comment: Some("dear".to_string()),
        }
    }

    fn service(
        surveys: MockExitSurveyRepository,
        rights: Rights,
    ) -> ExitSurveyServiceImpl<MockExitSurveyRepository, Rights, Rights> {
        ExitSurveyServiceImpl::new(
            surveys,
            Rights {
                may_delete: rights.may_delete,
                staff: rights.staff,
            },
            rights,
        )
    }

    #[tokio::test]
    async fn a_member_who_may_delete_stores_a_survey() {
        let organisation = OrganisationId(Uuid::from_u128(1));
        let mut surveys = MockExitSurveyRepository::new();
        surveys
            .expect_insert()
            .times(1)
            .withf(move |survey| {
                survey.organisation_id == organisation
                    && survey.reason == ExitReason::TooExpensive
                    && survey.score.map(|score| score.get()) == Some(2)
                    && survey.deployment_id.is_none()
            })
            .returning(|_| Box::pin(async { Ok(()) }));

        let id = service(surveys, member())
            .record(identity(), organisation, command(None))
            .await
            .unwrap();

        assert_ne!(id.0, Uuid::nil());
    }

    #[tokio::test]
    async fn a_caller_who_may_not_delete_writes_nothing_and_is_refused_first() {
        let mut surveys = MockExitSurveyRepository::new();
        surveys.expect_insert().never();
        surveys.expect_deployment_belongs_to().never();

        let refused = service(
            surveys,
            Rights {
                may_delete: false,
                staff: false,
            },
        )
        .record(
            identity(),
            OrganisationId(Uuid::nil()),
            CreateExitSurveyCommand {
                reason: "nope".to_string(),
                ..command(Some(DeploymentId(Uuid::nil())))
            },
        )
        .await;

        assert!(matches!(refused, Err(CoreError::PermissionDenied { .. })));
    }

    #[tokio::test]
    async fn an_invalid_field_is_refused_before_the_database_is_asked() {
        let mut surveys = MockExitSurveyRepository::new();
        surveys.expect_insert().never();
        surveys.expect_deployment_belongs_to().never();

        let refused = service(surveys, member())
            .record(
                identity(),
                OrganisationId(Uuid::nil()),
                CreateExitSurveyCommand {
                    score: Some(9),
                    ..command(Some(DeploymentId(Uuid::nil())))
                },
            )
            .await;

        assert!(matches!(
            refused,
            Err(CoreError::ExitSurvey(ExitSurveyError::Invalid {
                field: "score",
                ..
            }))
        ));
    }

    #[tokio::test]
    async fn a_deployment_of_another_organisation_is_refused_and_nothing_is_written() {
        let organisation = OrganisationId(Uuid::from_u128(1));
        let deployment = DeploymentId(Uuid::from_u128(2));
        let mut surveys = MockExitSurveyRepository::new();
        surveys
            .expect_deployment_belongs_to()
            .times(1)
            .withf(move |asked_organisation, asked_deployment| {
                *asked_organisation == organisation && *asked_deployment == deployment
            })
            .returning(|_, _| Box::pin(async { Ok(false) }));
        surveys.expect_insert().never();

        let refused = service(surveys, member())
            .record(identity(), organisation, command(Some(deployment)))
            .await;

        assert!(matches!(
            refused,
            Err(CoreError::ExitSurvey(ExitSurveyError::Invalid {
                field: "deployment_id",
                ..
            }))
        ));
    }

    #[tokio::test]
    async fn a_deployment_of_the_organisation_is_kept_on_the_survey() {
        let deployment = DeploymentId(Uuid::from_u128(2));
        let mut surveys = MockExitSurveyRepository::new();
        surveys
            .expect_deployment_belongs_to()
            .returning(|_, _| Box::pin(async { Ok(true) }));
        surveys
            .expect_insert()
            .times(1)
            .withf(move |survey| survey.deployment_id == Some(deployment))
            .returning(|_| Box::pin(async { Ok(()) }));

        service(surveys, member())
            .record(
                identity(),
                OrganisationId(Uuid::nil()),
                command(Some(deployment)),
            )
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_store_failure_is_not_swallowed() {
        let mut surveys = MockExitSurveyRepository::new();
        surveys.expect_insert().returning(|_| {
            Box::pin(async {
                Err(CoreError::DatabaseError {
                    message: "down".to_string(),
                })
            })
        });

        let failed = service(surveys, member())
            .record(identity(), OrganisationId(Uuid::nil()), command(None))
            .await;

        assert!(matches!(failed, Err(CoreError::DatabaseError { .. })));
    }

    #[tokio::test]
    async fn staff_reads_the_summary_asking_for_twenty_recent() {
        let mut surveys = MockExitSurveyRepository::new();
        surveys.expect_reason_counts().returning(|| {
            Box::pin(async {
                Ok(vec![ReasonCount {
                    reason: ExitReason::Other,
                    count: 3,
                }])
            })
        });
        surveys
            .expect_average_score()
            .returning(|| Box::pin(async { Ok(Some(4.0)) }));
        surveys
            .expect_recent()
            .times(1)
            .withf(|limit| *limit == 20)
            .returning(|_| Box::pin(async { Ok(vec![]) }));

        let summary = service(
            surveys,
            Rights {
                may_delete: false,
                staff: true,
            },
        )
        .summary(identity())
        .await
        .unwrap();

        assert_eq!(summary.total, 3);
        assert_eq!(summary.average_score, Some(4.0));
        assert_eq!(summary.reasons.len(), 6);
        assert_eq!(summary.reasons[0].reason, ExitReason::Other);
    }

    #[tokio::test]
    async fn a_member_who_is_not_staff_cannot_read_the_summary() {
        let mut surveys = MockExitSurveyRepository::new();
        surveys.expect_reason_counts().never();
        surveys.expect_average_score().never();
        surveys.expect_recent().never();

        let refused = service(surveys, member()).summary(identity()).await;

        assert!(matches!(
            refused,
            Err(CoreError::MissingPlatformRight { .. })
        ));
    }
}
