use std::future::Future;

use autharie_auth::Identity;
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use utoipa::ToSchema;

use crate::{
    CoreError,
    dataplane::{
        herald_identity::speaking_for, ports::DataPlaneRepository, value_objects::DataPlaneId,
    },
    deployments::{DeploymentId, network::NetworkAccess},
};

pub const FRESH_FOR: Duration = Duration::seconds(150);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
pub struct InstanceHealthReport {
    pub deployment_id: DeploymentId,
    pub ready: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstanceHealth {
    pub deployment_id: DeploymentId,
    pub ready: bool,
    pub reported_at: DateTime<Utc>,
}

impl InstanceHealth {
    pub fn is_fresh(&self, now: DateTime<Utc>) -> bool {
        now - self.reported_at < FRESH_FOR
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeSource {
    Public,
    InCluster { reachable: bool },
    Unobserved,
}

pub fn probe_source(
    network_access: &NetworkAccess,
    health: Option<&InstanceHealth>,
    now: DateTime<Utc>,
) -> ProbeSource {
    match (network_access, health) {
        (NetworkAccess::Restricted { .. }, Some(health)) if health.is_fresh(now) => {
            ProbeSource::InCluster {
                reachable: health.ready,
            }
        }
        (NetworkAccess::Restricted { .. }, Some(_)) => ProbeSource::Unobserved,
        _ => ProbeSource::Public,
    }
}

#[cfg_attr(test, mockall::automock)]
pub trait InstanceHealthRepository: Send + Sync {
    fn record_for_dataplane(
        &self,
        dataplane_id: DataPlaneId,
        reports: &[InstanceHealthReport],
        reported_at: DateTime<Utc>,
    ) -> impl Future<Output = Result<u64, CoreError>> + Send;

    fn list_all(&self) -> impl Future<Output = Result<Vec<InstanceHealth>, CoreError>> + Send;
}

pub struct InstanceHealthServiceImpl<R, DP>
where
    R: InstanceHealthRepository,
    DP: DataPlaneRepository,
{
    repository: R,
    dataplanes: DP,
}

impl<R, DP> InstanceHealthServiceImpl<R, DP>
where
    R: InstanceHealthRepository,
    DP: DataPlaneRepository,
{
    pub fn new(repository: R, dataplanes: DP) -> Self {
        Self {
            repository,
            dataplanes,
        }
    }

    pub async fn record(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
        reports: &[InstanceHealthReport],
    ) -> Result<u64, CoreError> {
        speaking_for(&self.dataplanes, &identity)
            .await?
            .is(dataplane_id)?;

        self.repository
            .record_for_dataplane(dataplane_id, reports, Utc::now())
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataplane::{
        entities::DataPlane,
        ports::MockDataPlaneRepository,
        value_objects::{Capacity, DataPlaneAllocation, Region},
    };
    use crate::deployments::network::AllowList;
    use chrono::TimeZone;
    use uuid::Uuid;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 20, 22, 30, 0).unwrap()
    }

    fn restricted() -> NetworkAccess {
        NetworkAccess::Restricted {
            allowed: AllowList::new(["203.0.113.0/24".parse().unwrap()]).unwrap(),
        }
    }

    fn health(ready: bool, age_seconds: i64) -> InstanceHealth {
        InstanceHealth {
            deployment_id: DeploymentId(Uuid::from_u128(1)),
            ready,
            reported_at: now() - Duration::seconds(age_seconds),
        }
    }

    #[test]
    fn a_restricted_deployment_with_a_fresh_ready_row_is_reachable_from_the_cluster() {
        assert_eq!(
            probe_source(&restricted(), Some(&health(true, 30)), now()),
            ProbeSource::InCluster { reachable: true }
        );
    }

    #[test]
    fn a_restricted_deployment_with_a_fresh_not_ready_row_is_unreachable_from_the_cluster() {
        assert_eq!(
            probe_source(&restricted(), Some(&health(false, 30)), now()),
            ProbeSource::InCluster { reachable: false }
        );
    }

    #[test]
    fn a_restricted_deployment_with_a_stale_row_is_unobserved() {
        assert_eq!(
            probe_source(&restricted(), Some(&health(true, 150)), now()),
            ProbeSource::Unobserved
        );
        assert_eq!(
            probe_source(&restricted(), Some(&health(false, 3600)), now()),
            ProbeSource::Unobserved
        );
    }

    #[test]
    fn a_row_just_under_the_freshness_limit_is_still_fresh() {
        assert_eq!(
            probe_source(&restricted(), Some(&health(true, 149)), now()),
            ProbeSource::InCluster { reachable: true }
        );
    }

    #[test]
    fn a_restricted_deployment_without_a_row_is_probed_publicly() {
        assert_eq!(
            probe_source(&restricted(), None, now()),
            ProbeSource::Public
        );
    }

    #[test]
    fn an_open_deployment_is_probed_publicly_whatever_rows_exist() {
        for row in [
            None,
            Some(health(true, 10)),
            Some(health(false, 10)),
            Some(health(true, 9999)),
        ] {
            assert_eq!(
                probe_source(&NetworkAccess::Open, row.as_ref(), now()),
                ProbeSource::Public
            );
        }
    }

    fn herald_of(dataplane_id: DataPlaneId) -> MockDataPlaneRepository {
        let mut dataplanes = MockDataPlaneRepository::new();
        dataplanes
            .expect_find_by_herald_subject()
            .returning(move |_| {
                let mut dataplane = DataPlane::new(
                    DataPlaneAllocation::Shared,
                    Region::new("test"),
                    Capacity::new(8_000, 16_384, 200).unwrap(),
                );
                dataplane.id = dataplane_id;
                Box::pin(async move { Ok(Some(dataplane)) })
            });
        dataplanes
    }

    fn caller() -> Identity {
        Identity::Client(autharie_auth::Client {
            id: "herald".to_string(),
            client_id: "herald".to_string(),
            roles: vec![],
            scopes: vec![],
            act: None,
        })
    }

    fn report() -> InstanceHealthReport {
        InstanceHealthReport {
            deployment_id: DeploymentId(Uuid::from_u128(1)),
            ready: true,
        }
    }

    #[tokio::test]
    async fn a_batch_is_recorded_with_the_control_plane_clock_for_the_calling_data_plane() {
        let plane = DataPlaneId(Uuid::from_u128(7));
        let mut repository = MockInstanceHealthRepository::new();
        repository
            .expect_record_for_dataplane()
            .withf(move |id, reports, at| {
                *id == plane && reports.len() == 1 && Utc::now() - *at < Duration::seconds(5)
            })
            .returning(|_, _, _| Box::pin(async { Ok(1) }));

        let service = InstanceHealthServiceImpl::new(repository, herald_of(plane));

        assert_eq!(
            service.record(caller(), plane, &[report()]).await.unwrap(),
            1
        );
    }

    #[tokio::test]
    async fn a_herald_cannot_report_for_another_data_plane() {
        let mut repository = MockInstanceHealthRepository::new();
        repository.expect_record_for_dataplane().never();
        let service =
            InstanceHealthServiceImpl::new(repository, herald_of(DataPlaneId(Uuid::from_u128(7))));

        let refused = service
            .record(caller(), DataPlaneId(Uuid::from_u128(8)), &[report()])
            .await
            .expect_err("reported for somebody else");

        assert!(matches!(refused, CoreError::PermissionDenied { .. }));
    }

    #[tokio::test]
    async fn a_caller_that_is_not_a_known_herald_is_refused() {
        let mut dataplanes = MockDataPlaneRepository::new();
        dataplanes
            .expect_find_by_herald_subject()
            .returning(|_| Box::pin(async { Ok(None) }));
        let mut repository = MockInstanceHealthRepository::new();
        repository.expect_record_for_dataplane().never();
        let service = InstanceHealthServiceImpl::new(repository, dataplanes);

        let refused = service
            .record(caller(), DataPlaneId(Uuid::from_u128(7)), &[report()])
            .await
            .expect_err("a stranger reported");

        assert!(matches!(refused, CoreError::PermissionDenied { .. }));
    }
}
