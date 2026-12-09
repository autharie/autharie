use autharie_auth::Identity;
use autharie_permission::Permissions;

use crate::{
    CoreError,
    dataplane::{
        herald_identity::{hosting, speaking_for},
        ports::DataPlaneRepository,
    },
    deployments::ports::DeploymentRepository,
    metrics::{
        MetricKind, MetricPoint, MetricSeries, TimeRange, active_users,
        commands::{ActiveUsersQuery, DeploymentUsageQuery, RecordMetricBucketCommand},
        ports::{MetricsReadRepository, MetricsService, MetricsWriteRepository},
    },
    organisation::OrganisationId,
    role::ports::PermissionProvider,
};

pub struct MetricsServiceImpl<R, P, DP, D>
where
    R: MetricsWriteRepository + MetricsReadRepository,
    P: PermissionProvider,
    DP: DataPlaneRepository,
    D: DeploymentRepository,
{
    metrics_repository: R,
    permission_provider: P,
    dataplanes: DP,
    deployments: D,
}

impl<R, P, DP, D> MetricsServiceImpl<R, P, DP, D>
where
    R: MetricsWriteRepository + MetricsReadRepository,
    P: PermissionProvider,
    DP: DataPlaneRepository,
    D: DeploymentRepository,
{
    pub fn new(
        metrics_repository: R,
        permission_provider: P,
        dataplanes: DP,
        deployments: D,
    ) -> Self {
        Self {
            metrics_repository,
            permission_provider,
            dataplanes,
            deployments,
        }
    }

    async fn require_view_instances(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        let permissions = self
            .permission_provider
            .permissions_for_organisation(identity, organisation_id)
            .await?;

        if !permissions.can(Permissions::VIEW_INSTANCES) {
            return Err(CoreError::PermissionDenied {
                reason: "viewing usage metrics requires VIEW_INSTANCES".to_string(),
            });
        }

        Ok(())
    }
}

impl<R, P, DP, D> MetricsService for MetricsServiceImpl<R, P, DP, D>
where
    R: MetricsWriteRepository + MetricsReadRepository,
    P: PermissionProvider,
    DP: DataPlaneRepository,
    D: DeploymentRepository,
{
    async fn record_bucket(
        &self,
        identity: Identity,
        command: RecordMetricBucketCommand,
    ) -> Result<(), CoreError> {
        let speaking = speaking_for(&self.dataplanes, &identity).await?;
        hosting(&self.deployments, &speaking, command.deployment_id).await?;

        let point = MetricPoint {
            deployment_id: command.deployment_id,
            metric: command.metric,
            bucket: command.bucket,
            value: command.value,
        };

        self.metrics_repository.record_bucket(point).await
    }

    async fn usage_for_deployment(
        &self,
        identity: Identity,
        query: DeploymentUsageQuery,
    ) -> Result<MetricSeries, CoreError> {
        self.require_view_instances(identity, query.organisation_id)
            .await?;

        let range = query.range()?;
        self.metrics_repository
            .series_for_deployment(
                query.organisation_id,
                query.deployment_id,
                query.metric,
                range,
            )
            .await
    }

    async fn active_users_for_deployment(
        &self,
        identity: Identity,
        query: ActiveUsersQuery,
    ) -> Result<Option<u64>, CoreError> {
        self.require_view_instances(identity, query.organisation_id)
            .await?;

        let range = TimeRange::new(query.at - query.window, query.at)?;
        let series = self
            .metrics_repository
            .series_for_deployment(
                query.organisation_id,
                query.deployment_id,
                MetricKind::ActiveUsers,
                range,
            )
            .await?;

        Ok(active_users(&series.points, query.at, query.window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataplane::entities::DataPlane;
    use crate::dataplane::ports::MockDataPlaneRepository;
    use crate::dataplane::value_objects::{
        Capacity, DataPlaneAllocation, DataPlaneId, DeploymentResources, Region,
    };
    use crate::deployments::environment::Environment;
    use crate::deployments::network::NetworkAccess;
    use crate::deployments::ports::MockDeploymentRepository;
    use crate::deployments::{
        Deployment, DeploymentId, DeploymentKind, DeploymentName, DeploymentStatus,
    };
    use crate::metrics::ports::{MockMetricsReadRepository, MockMetricsWriteRepository};
    use crate::metrics::{MetricBucket, ReportedBucket};
    use crate::role::ports::MockPermissionProvider;
    use crate::user::UserId;
    use crate::version::Version;
    use autharie_auth::{Client, User};
    use chrono::{DateTime, Duration, Utc};
    use uuid::Uuid;

    /// `MetricsServiceImpl` needs one type that is both a write and a read
    /// repository, matching the concrete Postgres adapter. Mockall generates
    /// a separate mock struct per trait, so this delegates to one of each.
    #[derive(Default)]
    struct TestRepository {
        write: MockMetricsWriteRepository,
        read: MockMetricsReadRepository,
    }

    impl MetricsWriteRepository for TestRepository {
        async fn record_bucket(&self, point: MetricPoint) -> Result<(), CoreError> {
            self.write.record_bucket(point).await
        }
    }

    impl MetricsReadRepository for TestRepository {
        async fn series_for_deployment(
            &self,
            organisation_id: OrganisationId,
            deployment_id: DeploymentId,
            metric: MetricKind,
            range: TimeRange,
        ) -> Result<MetricSeries, CoreError> {
            self.read
                .series_for_deployment(organisation_id, deployment_id, metric, range)
                .await
        }
    }

    fn identity() -> Identity {
        Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: "user-1".to_string(),
            username: "user".to_string(),
            email: None,
            name: None,
            roles: vec![],
        })
    }

    fn allow(permissions: Permissions) -> MockPermissionProvider {
        let mut provider = MockPermissionProvider::new();
        provider
            .expect_permissions_for_organisation()
            .returning(move |_, _| {
                let permissions = permissions;
                Box::pin(async move { Ok(permissions) })
            });
        provider
    }

    fn at() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
            .expect("a valid instant")
            .with_timezone(&Utc)
    }

    const HOST: u128 = 9;

    type Service = MetricsServiceImpl<
        TestRepository,
        MockPermissionProvider,
        MockDataPlaneRepository,
        MockDeploymentRepository,
    >;

    fn service(repository: TestRepository, permissions: MockPermissionProvider) -> Service {
        MetricsServiceImpl::new(
            repository,
            permissions,
            MockDataPlaneRepository::new(),
            MockDeploymentRepository::new(),
        )
    }

    fn herald() -> Identity {
        Identity::Client(Client {
            id: "herald-subject".to_string(),
            client_id: "herald".to_string(),
            roles: vec![],
            scopes: vec![],
            act: None,
        })
    }

    fn speaking_for_dataplane(dataplane: Option<u128>) -> MockDataPlaneRepository {
        let mut dataplanes = MockDataPlaneRepository::new();
        dataplanes
            .expect_find_by_herald_subject()
            .returning(move |_| {
                let found = dataplane.map(|id| {
                    let mut found = DataPlane::new(
                        DataPlaneAllocation::Shared,
                        Region::new("somewhere"),
                        Capacity::new(1000, 1024, 10).unwrap(),
                    );
                    found.id = DataPlaneId(Uuid::from_u128(id));
                    found
                });
                Box::pin(async move { Ok(found) })
            });
        dataplanes
    }

    fn hosted_on(dataplane: u128) -> MockDeploymentRepository {
        let mut deployments = MockDeploymentRepository::new();
        deployments.expect_get_by_id().returning(move |id| {
            let at = Utc::now();
            let found = Deployment {
                topology: Default::default(),
                id,
                organisation_id: OrganisationId(Uuid::from_u128(1)),
                dataplane_id: DataPlaneId(Uuid::from_u128(dataplane)),
                name: DeploymentName("auth".to_string()),
                kind: DeploymentKind::Ferriskey,
                version: Version::new(26, 0, 0),
                status: DeploymentStatus::Successful,
                namespace: "tenant-a".to_string(),
                environment: Environment::Development,
                offer: None,
                restored_from: None,
                resources: DeploymentResources::DEFAULT,
                created_by: UserId(Uuid::from_u128(2)),
                created_at: at,
                updated_at: at,
                deployed_at: None,
                deleted_at: None,
                auto_upgrade: Default::default(),
                maintenance_window: None,
                network_access: NetworkAccess::Open,
                last_verified_restore_at: None,
                last_restore_drill_seconds: None,
                log_shipping_enabled: false,
                failure_reason: None,
                iam_settings: Default::default(),
                distribution: Default::default(),
            };
            Box::pin(async move { Ok(Some(found)) })
        });
        deployments
    }

    fn recording(times: usize) -> TestRepository {
        let mut write = MockMetricsWriteRepository::new();
        write
            .expect_record_bucket()
            .times(times)
            .returning(|_| Box::pin(async { Ok(()) }));

        TestRepository {
            write,
            read: MockMetricsReadRepository::new(),
        }
    }

    fn a_bucket() -> RecordMetricBucketCommand {
        RecordMetricBucketCommand::new(DeploymentId(Uuid::new_v4()), MetricKind::Requests, at(), 42)
    }

    #[tokio::test]
    async fn the_data_plane_hosting_a_deployment_records_its_buckets() {
        let service = MetricsServiceImpl::new(
            recording(1),
            allow(Permissions::empty()),
            speaking_for_dataplane(Some(HOST)),
            hosted_on(HOST),
        );

        assert!(service.record_bucket(herald(), a_bucket()).await.is_ok());
    }

    #[tokio::test]
    async fn a_caller_that_is_not_a_data_plane_records_nothing() {
        let service = MetricsServiceImpl::new(
            recording(0),
            allow(Permissions::ADMINISTRATOR),
            speaking_for_dataplane(None),
            hosted_on(HOST),
        );

        let refused = service.record_bucket(identity(), a_bucket()).await;

        assert!(matches!(refused, Err(CoreError::PermissionDenied { .. })));
    }

    #[tokio::test]
    async fn a_data_plane_records_nothing_for_a_deployment_hosted_elsewhere() {
        let service = MetricsServiceImpl::new(
            recording(0),
            allow(Permissions::empty()),
            speaking_for_dataplane(Some(HOST + 1)),
            hosted_on(HOST),
        );

        let refused = service.record_bucket(herald(), a_bucket()).await;

        assert!(matches!(refused, Err(CoreError::PermissionDenied { .. })));
    }

    #[tokio::test]
    async fn reading_usage_without_view_instances_is_refused() {
        let repository = TestRepository::default();
        let service = service(repository, allow(Permissions::empty()));

        let query = DeploymentUsageQuery::new(
            OrganisationId(Uuid::new_v4()),
            DeploymentId(Uuid::new_v4()),
            MetricKind::Requests,
            at() - Duration::hours(1),
            at(),
        );

        let result = service.usage_for_deployment(identity(), query).await;
        assert!(matches!(result, Err(CoreError::PermissionDenied { .. })));
    }

    /// A read mock that hands back an empty series for whatever deployment
    /// and metric it is asked for, so a test can focus on the permission
    /// check rather than on the data.
    fn read_repository_returning_an_empty_series() -> MockMetricsReadRepository {
        let mut read = MockMetricsReadRepository::new();
        read.expect_series_for_deployment().times(1).returning(
            |_organisation_id, deployment_id, metric, _range| {
                Box::pin(async move {
                    Ok(MetricSeries {
                        deployment_id,
                        metric,
                        points: vec![],
                    })
                })
            },
        );
        read
    }

    #[tokio::test]
    async fn reading_usage_with_view_instances_reaches_the_repository() {
        let repository = TestRepository {
            write: MockMetricsWriteRepository::new(),
            read: read_repository_returning_an_empty_series(),
        };
        let service = service(repository, allow(Permissions::VIEW_INSTANCES));

        let query = DeploymentUsageQuery::new(
            OrganisationId(Uuid::new_v4()),
            DeploymentId(Uuid::new_v4()),
            MetricKind::Requests,
            at() - Duration::hours(1),
            at(),
        );

        let result = service.usage_for_deployment(identity(), query).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn an_administrator_may_read_usage_without_the_named_permission() {
        let repository = TestRepository {
            write: MockMetricsWriteRepository::new(),
            read: read_repository_returning_an_empty_series(),
        };
        let service = service(repository, allow(Permissions::ADMINISTRATOR));

        let query = DeploymentUsageQuery::new(
            OrganisationId(Uuid::new_v4()),
            DeploymentId(Uuid::new_v4()),
            MetricKind::Requests,
            at() - Duration::hours(1),
            at(),
        );

        let result = service.usage_for_deployment(identity(), query).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn active_users_without_view_instances_is_refused() {
        let repository = TestRepository::default();
        let service = service(repository, allow(Permissions::empty()));

        let query = ActiveUsersQuery::new(
            OrganisationId(Uuid::new_v4()),
            DeploymentId(Uuid::new_v4()),
            at(),
            Duration::minutes(30),
        );

        let result = service.active_users_for_deployment(identity(), query).await;
        assert!(matches!(result, Err(CoreError::PermissionDenied { .. })));
    }

    /// This is the service-level guarantee #123 is really about: whatever the
    /// repository hands back, the count that reaches a caller is the one
    /// [`crate::metrics::active_users`] produces, not a sum computed here.
    #[tokio::test]
    async fn active_users_for_a_deployment_delegates_to_the_one_definition() {
        let deployment_id = DeploymentId(Uuid::new_v4());
        let mut read = MockMetricsReadRepository::new();
        read.expect_series_for_deployment().times(1).returning(
            move |organisation_id, deployment_id, metric, _range| {
                let _ = organisation_id;
                Box::pin(async move {
                    Ok(MetricSeries {
                        deployment_id,
                        metric,
                        points: vec![
                            ReportedBucket {
                                bucket: MetricBucket::containing(at() - Duration::minutes(20)),
                                value: 3,
                            },
                            ReportedBucket {
                                bucket: MetricBucket::containing(at() - Duration::minutes(5)),
                                value: 8,
                            },
                        ],
                    })
                })
            },
        );

        let repository = TestRepository {
            write: MockMetricsWriteRepository::new(),
            read,
        };
        let service = service(repository, allow(Permissions::VIEW_INSTANCES));

        let query = ActiveUsersQuery::new(
            OrganisationId(Uuid::new_v4()),
            deployment_id,
            at(),
            Duration::minutes(30),
        );

        let result = service
            .active_users_for_deployment(identity(), query)
            .await
            .expect("permitted");

        assert_eq!(
            result,
            Some(8),
            "the most recent bucket, not the sum of both"
        );
    }
}
