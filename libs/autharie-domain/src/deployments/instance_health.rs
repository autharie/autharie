use std::collections::HashMap;
use std::future::Future;

use autharie_auth::Identity;
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    CoreError,
    dataplane::{
        herald_identity::speaking_for, ports::DataPlaneRepository, value_objects::DataPlaneId,
    },
    deployments::{DeploymentId, network::NetworkAccess, ports::DeploymentRepository},
    signals::{Signal, SignalId, SignalKind, SignalSubject},
};

pub const FRESH_FOR: Duration = Duration::seconds(150);

const REPORTED_TEXT_LIMIT: usize = 600;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
pub struct InstanceHealthReport {
    pub deployment_id: DeploymentId,
    pub ready: bool,
    /// Whether the instance's database archives its WAL. Absent when the
    /// data plane could not tell, which changes nothing.
    #[serde(default)]
    pub wal_archiving: Option<WalArchivingReport>,
}

/// What the data plane read on the instance about its WAL archiving.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum WalArchivingReport {
    Healthy,
    /// `reason` and `message` are CloudNativePG's, as the operator copied them.
    Failing {
        reason: String,
        message: String,
    },
}

/// What a batch of reports does to the WAL archiving signals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WalArchivingSignal {
    Open(Signal),
    Close { dedup_key: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceHealthRecorded {
    pub recorded: u64,
    pub wal_archiving: Vec<WalArchivingSignal>,
}

pub fn wal_archiving_dedup_key(deployment_id: DeploymentId) -> String {
    format!("deployment-archiving_failing-{}", deployment_id.0)
}

/// The signals a batch opens or closes. Only deployments of the reporting
/// plane count, keyed to their names; a report that could not tell is left
/// out.
pub fn wal_archiving_signals(
    reports: &[InstanceHealthReport],
    owned: &HashMap<DeploymentId, &str>,
    now: DateTime<Utc>,
) -> Vec<WalArchivingSignal> {
    reports
        .iter()
        .filter_map(|report| {
            let name = owned.get(&report.deployment_id)?;
            let dedup_key = wal_archiving_dedup_key(report.deployment_id);
            Some(match report.wal_archiving.as_ref()? {
                WalArchivingReport::Healthy => WalArchivingSignal::Close { dedup_key },
                WalArchivingReport::Failing { reason, message } => {
                    WalArchivingSignal::Open(Signal::open(
                        SignalId(Uuid::new_v4()),
                        SignalKind::ArchivingFailing,
                        SignalSubject::Deployment {
                            id: report.deployment_id,
                        },
                        dedup_key,
                        format!(
                            "Deployment {name} cannot archive its WAL ({}): {}. Its database keeps every segment until its volume is full.",
                            bounded(reason),
                            bounded(message)
                        ),
                        now,
                    ))
                }
            })
        })
        .collect()
}

fn bounded(text: &str) -> String {
    let text = text.trim();
    match text.char_indices().nth(REPORTED_TEXT_LIMIT) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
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

pub struct InstanceHealthServiceImpl<R, DP, D>
where
    R: InstanceHealthRepository,
    DP: DataPlaneRepository,
    D: DeploymentRepository,
{
    repository: R,
    dataplanes: DP,
    deployments: D,
}

impl<R, DP, D> InstanceHealthServiceImpl<R, DP, D>
where
    R: InstanceHealthRepository,
    DP: DataPlaneRepository,
    D: DeploymentRepository,
{
    pub fn new(repository: R, dataplanes: DP, deployments: D) -> Self {
        Self {
            repository,
            dataplanes,
            deployments,
        }
    }

    pub async fn record(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
        reports: &[InstanceHealthReport],
    ) -> Result<InstanceHealthRecorded, CoreError> {
        speaking_for(&self.dataplanes, &identity)
            .await?
            .is(dataplane_id)?;

        let now = Utc::now();
        let recorded = self
            .repository
            .record_for_dataplane(dataplane_id, reports, now)
            .await?;

        let wal_archiving = if reports.iter().any(|report| report.wal_archiving.is_some()) {
            let deployments = self.deployments.list_by_dataplane(&dataplane_id).await?;
            let owned: HashMap<DeploymentId, &str> = deployments
                .iter()
                .map(|deployment| (deployment.id, deployment.name.0.as_str()))
                .collect();
            wal_archiving_signals(reports, &owned, now)
        } else {
            Vec::new()
        };

        Ok(InstanceHealthRecorded {
            recorded,
            wal_archiving,
        })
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
    use crate::deployments::ports::MockDeploymentRepository;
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
            wal_archiving: None,
        }
    }

    fn no_deployments() -> MockDeploymentRepository {
        let mut deployments = MockDeploymentRepository::new();
        deployments.expect_list_by_dataplane().never();
        deployments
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

        let service =
            InstanceHealthServiceImpl::new(repository, herald_of(plane), no_deployments());

        assert_eq!(
            service.record(caller(), plane, &[report()]).await.unwrap(),
            InstanceHealthRecorded {
                recorded: 1,
                wal_archiving: Vec::new(),
            }
        );
    }

    #[tokio::test]
    async fn a_herald_cannot_report_for_another_data_plane() {
        let mut repository = MockInstanceHealthRepository::new();
        repository.expect_record_for_dataplane().never();
        let service = InstanceHealthServiceImpl::new(
            repository,
            herald_of(DataPlaneId(Uuid::from_u128(7))),
            no_deployments(),
        );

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
        let service = InstanceHealthServiceImpl::new(repository, dataplanes, no_deployments());

        let refused = service
            .record(caller(), DataPlaneId(Uuid::from_u128(7)), &[report()])
            .await
            .expect_err("a stranger reported");

        assert!(matches!(refused, CoreError::PermissionDenied { .. }));
    }

    fn failing(message: &str) -> Option<WalArchivingReport> {
        Some(WalArchivingReport::Failing {
            reason: "ContinuousArchivingFailing".to_string(),
            message: message.to_string(),
        })
    }

    fn reporting(id: u128, wal_archiving: Option<WalArchivingReport>) -> InstanceHealthReport {
        InstanceHealthReport {
            deployment_id: DeploymentId(Uuid::from_u128(id)),
            ready: true,
            wal_archiving,
        }
    }

    fn owned(ids: &[(u128, &'static str)]) -> HashMap<DeploymentId, &'static str> {
        ids.iter()
            .map(|(id, name)| (DeploymentId(Uuid::from_u128(*id)), *name))
            .collect()
    }

    /// @spec-dhalert-11
    #[test]
    fn a_failing_archive_opens_a_signal_on_the_deployment_with_what_went_wrong() {
        let signals = wal_archiving_signals(
            &[reporting(1, failing("exit status 4"))],
            &owned(&[(1, "acme-staging")]),
            now(),
        );

        let [WalArchivingSignal::Open(signal)] = signals.as_slice() else {
            panic!("one signal opened, got {signals:?}");
        };
        assert_eq!(signal.kind, SignalKind::ArchivingFailing);
        assert_eq!(
            signal.subject,
            SignalSubject::Deployment {
                id: DeploymentId(Uuid::from_u128(1))
            }
        );
        assert_eq!(
            signal.dedup_key,
            "deployment-archiving_failing-00000000-0000-0000-0000-000000000001"
        );
        assert_eq!(
            signal.message,
            "Deployment acme-staging cannot archive its WAL (ContinuousArchivingFailing): exit status 4. Its database keeps every segment until its volume is full."
        );
        assert_eq!(signal.opened_at, now());
    }

    /// @spec-dhalert-11
    #[test]
    fn a_healthy_archive_closes_the_signal() {
        assert_eq!(
            wal_archiving_signals(
                &[reporting(1, Some(WalArchivingReport::Healthy))],
                &owned(&[(1, "acme")]),
                now(),
            ),
            vec![WalArchivingSignal::Close {
                dedup_key: wal_archiving_dedup_key(DeploymentId(Uuid::from_u128(1)))
            }]
        );
    }

    #[test]
    fn an_archive_nobody_could_read_changes_nothing() {
        assert_eq!(
            wal_archiving_signals(&[reporting(1, None)], &owned(&[(1, "acme")]), now()),
            Vec::new()
        );
    }

    /// @spec-dhalert-15
    #[test]
    fn a_deployment_of_another_plane_is_ignored() {
        assert_eq!(
            wal_archiving_signals(
                &[
                    reporting(2, failing("exit status 4")),
                    reporting(3, Some(WalArchivingReport::Healthy)),
                ],
                &owned(&[(1, "acme")]),
                now(),
            ),
            Vec::new()
        );
    }

    #[test]
    fn a_long_reported_message_is_cut() {
        let signals = wal_archiving_signals(
            &[reporting(1, failing(&"x".repeat(5000)))],
            &owned(&[(1, "acme")]),
            now(),
        );

        let [WalArchivingSignal::Open(signal)] = signals.as_slice() else {
            panic!("one signal opened");
        };
        assert!(signal.message.chars().count() < 800);
        assert!(signal.message.contains("x…"));
    }

    #[test]
    fn the_report_reads_what_herald_sends_and_what_an_older_herald_sends() {
        let reports: Vec<InstanceHealthReport> = serde_json::from_value(serde_json::json!([
            {
                "deployment_id": "00000000-0000-0000-0000-000000000001",
                "ready": true,
                "wal_archiving": {
                    "state": "failing",
                    "reason": "ContinuousArchivingFailing",
                    "message": "exit status 4"
                }
            },
            {
                "deployment_id": "00000000-0000-0000-0000-000000000001",
                "ready": true,
                "wal_archiving": { "state": "healthy" }
            },
            { "deployment_id": "00000000-0000-0000-0000-000000000001", "ready": false }
        ]))
        .unwrap();

        assert_eq!(
            reports,
            vec![
                reporting(1, failing("exit status 4")),
                reporting(1, Some(WalArchivingReport::Healthy)),
                InstanceHealthReport {
                    ready: false,
                    ..reporting(1, None)
                },
            ]
        );
    }

    #[tokio::test]
    async fn the_signals_of_a_batch_are_named_after_the_plane_deployments() {
        let plane = DataPlaneId(Uuid::from_u128(7));
        let mut repository = MockInstanceHealthRepository::new();
        repository
            .expect_record_for_dataplane()
            .returning(|_, _, _| Box::pin(async { Ok(1) }));
        let mut deployments = MockDeploymentRepository::new();
        deployments
            .expect_list_by_dataplane()
            .times(1)
            .withf(move |id| *id == plane)
            .returning(|_| Box::pin(async { Ok(vec![deployment_named(1, "acme-staging")]) }));

        let service = InstanceHealthServiceImpl::new(repository, herald_of(plane), deployments);
        let recorded = service
            .record(caller(), plane, &[reporting(1, failing("exit status 4"))])
            .await
            .unwrap();

        let [WalArchivingSignal::Open(signal)] = recorded.wal_archiving.as_slice() else {
            panic!("one signal opened, got {:?}", recorded.wal_archiving);
        };
        assert!(signal.message.starts_with("Deployment acme-staging "));
    }

    fn deployment_named(id: u128, name: &str) -> crate::deployments::Deployment {
        use crate::deployments::{
            Deployment, DeploymentKind, DeploymentName, DeploymentStatus, environment::Environment,
        };

        Deployment {
            topology: Default::default(),
            id: DeploymentId(Uuid::from_u128(id)),
            organisation_id: crate::organisation::OrganisationId(Uuid::from_u128(9)),
            dataplane_id: DataPlaneId(Uuid::from_u128(7)),
            name: DeploymentName(name.to_string()),
            resources: crate::dataplane::value_objects::DeploymentResources::DEFAULT,
            kind: DeploymentKind::Ferriskey,
            version: crate::version::Version::new(25, 0, 0),
            status: DeploymentStatus::Successful,
            namespace: "ns".to_string(),
            environment: Environment::Development,
            offer: None,
            restored_from: None,
            created_by: crate::user::UserId(Uuid::from_u128(10)),
            created_at: now(),
            updated_at: now(),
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
        }
    }
}
