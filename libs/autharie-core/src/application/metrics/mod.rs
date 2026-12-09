use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    metrics::{
        MetricSeries,
        commands::{ActiveUsersQuery, DeploymentUsageQuery, RecordMetricBucketCommand},
        ports::MetricsService,
        service::MetricsServiceImpl,
    },
};
use autharie_macros::transactional;

use crate::{AutharieService, infrastructure::role::permissions_in};

impl MetricsService for AutharieService {
    #[transactional(metrics, data_plane, deployment)]
    async fn record_bucket(
        &self,
        identity: Identity,
        command: RecordMetricBucketCommand,
    ) -> Result<(), CoreError> {
        MetricsServiceImpl::new(
            metrics_repository,
            permissions_in(&tx),
            data_plane_repository,
            deployment_repository,
        )
        .record_bucket(identity, command)
        .await
    }

    #[transactional(metrics, data_plane, deployment)]
    async fn usage_for_deployment(
        &self,
        identity: Identity,
        query: DeploymentUsageQuery,
    ) -> Result<MetricSeries, CoreError> {
        MetricsServiceImpl::new(
            metrics_repository,
            permissions_in(&tx),
            data_plane_repository,
            deployment_repository,
        )
        .usage_for_deployment(identity, query)
        .await
    }

    #[transactional(metrics, data_plane, deployment)]
    async fn active_users_for_deployment(
        &self,
        identity: Identity,
        query: ActiveUsersQuery,
    ) -> Result<Option<u64>, CoreError> {
        MetricsServiceImpl::new(
            metrics_repository,
            permissions_in(&tx),
            data_plane_repository,
            deployment_repository,
        )
        .active_users_for_deployment(identity, query)
        .await
    }
}
