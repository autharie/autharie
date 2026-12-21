use std::sync::Arc;

use futures::future::join_all;
use serde::Serialize;
use tracing::warn;

use crate::domain::deployment_registry::DeploymentRegistry;
use crate::domain::entities::dataplane::DataPlaneId;
use crate::domain::entities::deployment::{DeploymentId, DeploymentKind};
use crate::domain::ports::{ControlPlaneRepository, InstanceHealthSource, WalArchivingSource};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstanceHealthCheck {
    pub deployment_id: DeploymentId,
    pub ready: bool,
    /// Left out when the instance could not be read: the control plane then
    /// keeps what it last knew rather than taking silence for good news.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wal_archiving: Option<WalArchiving>,
}

/// Whether the instance's database ships its WAL, as the operator reports it
/// on the instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum WalArchiving {
    Healthy,
    Failing { reason: String, message: String },
}

pub struct InstanceHealthReporter<CP, S, W>
where
    CP: ControlPlaneRepository,
    S: InstanceHealthSource,
    W: WalArchivingSource,
{
    control_plane: Arc<CP>,
    source: Arc<S>,
    archiving: Arc<W>,
    registry: DeploymentRegistry,
    dataplane_id: DataPlaneId,
}

impl<CP, S, W> InstanceHealthReporter<CP, S, W>
where
    CP: ControlPlaneRepository,
    S: InstanceHealthSource,
    W: WalArchivingSource,
{
    pub fn new(
        control_plane: Arc<CP>,
        source: Arc<S>,
        archiving: Arc<W>,
        registry: DeploymentRegistry,
        dataplane_id: DataPlaneId,
    ) -> Self {
        Self {
            control_plane,
            source,
            archiving,
            registry,
            dataplane_id,
        }
    }

    pub async fn report(&self) {
        let targets = self.registry.targets().await;
        let checks = join_all(
            targets
                .iter()
                .filter(|target| target.kind == DeploymentKind::Ferriskey)
                .map(|target| async {
                    let (ready, wal_archiving) = futures::join!(
                        self.source.is_ready(target),
                        self.archiving.wal_archiving(target)
                    );
                    InstanceHealthCheck {
                        deployment_id: target.deployment_id.clone(),
                        ready,
                        wal_archiving,
                    }
                }),
        )
        .await;

        if checks.is_empty() {
            return;
        }

        if let Err(error) = self
            .control_plane
            .report_instance_health(&self.dataplane_id, &checks)
            .await
        {
            warn!(%error, "instance health could not be reported: the next tick sends a new batch");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::entities::deployment::Deployment;
    use crate::domain::entities::logs::OrganisationId;
    use crate::domain::error::HeraldError;
    use crate::domain::ports::{
        MockControlPlaneRepository, MockInstanceHealthSource, MockWalArchivingSource,
    };

    fn deployment(id: &str, kind: Option<DeploymentKind>, namespace: Option<&str>) -> Deployment {
        Deployment {
            id: DeploymentId::new(id),
            dataplane_id: DataPlaneId::new("dp-1"),
            organisation_id: OrganisationId::new("org-1"),
            name: id.to_string(),
            kind,
            namespace: namespace.map(str::to_string),
            log_shipping_enabled: false,
            transition: None,
            changed_at: None,
        }
    }

    async fn registry(deployments: &[Deployment]) -> DeploymentRegistry {
        let registry = DeploymentRegistry::new();
        registry.replace(deployments).await;
        registry
    }

    fn archiving_healthy() -> MockWalArchivingSource {
        let mut archiving = MockWalArchivingSource::new();
        archiving
            .expect_wal_archiving()
            .returning(|_| Box::pin(async { Some(WalArchiving::Healthy) }));
        archiving
    }

    fn reporter(
        control_plane: MockControlPlaneRepository,
        source: MockInstanceHealthSource,
        registry: DeploymentRegistry,
    ) -> InstanceHealthReporter<
        MockControlPlaneRepository,
        MockInstanceHealthSource,
        MockWalArchivingSource,
    > {
        reporter_reading(control_plane, source, archiving_healthy(), registry)
    }

    fn reporter_reading(
        control_plane: MockControlPlaneRepository,
        source: MockInstanceHealthSource,
        archiving: MockWalArchivingSource,
        registry: DeploymentRegistry,
    ) -> InstanceHealthReporter<
        MockControlPlaneRepository,
        MockInstanceHealthSource,
        MockWalArchivingSource,
    > {
        InstanceHealthReporter::new(
            Arc::new(control_plane),
            Arc::new(source),
            Arc::new(archiving),
            registry,
            DataPlaneId::new("dp-1"),
        )
    }

    #[tokio::test]
    async fn each_check_carries_what_the_instance_says_about_its_wal_archiving() {
        let mut source = MockInstanceHealthSource::new();
        source
            .expect_is_ready()
            .returning(|_| Box::pin(async { true }));
        let mut archiving = MockWalArchivingSource::new();
        archiving.expect_wal_archiving().returning(|target| {
            let state = match target.deployment_id.0.as_str() {
                "failing" => Some(WalArchiving::Failing {
                    reason: "ContinuousArchivingFailing".to_string(),
                    message: "exit status 4".to_string(),
                }),
                "healthy" => Some(WalArchiving::Healthy),
                _ => None,
            };
            Box::pin(async move { state })
        });
        let mut control_plane = MockControlPlaneRepository::new();
        control_plane
            .expect_report_instance_health()
            .times(1)
            .withf(|_, checks| {
                let mut checks = checks.to_vec();
                checks.sort_by(|a, b| a.deployment_id.0.cmp(&b.deployment_id.0));
                checks
                    == vec![
                        InstanceHealthCheck {
                            deployment_id: DeploymentId::new("failing"),
                            ready: true,
                            wal_archiving: Some(WalArchiving::Failing {
                                reason: "ContinuousArchivingFailing".to_string(),
                                message: "exit status 4".to_string(),
                            }),
                        },
                        InstanceHealthCheck {
                            deployment_id: DeploymentId::new("healthy"),
                            ready: true,
                            wal_archiving: Some(WalArchiving::Healthy),
                        },
                        InstanceHealthCheck {
                            deployment_id: DeploymentId::new("unread"),
                            ready: true,
                            wal_archiving: None,
                        },
                    ]
            })
            .returning(|_, _| Box::pin(async { Ok(()) }));
        let registry = registry(&[
            deployment("failing", Some(DeploymentKind::Ferriskey), Some("ns-1")),
            deployment("healthy", Some(DeploymentKind::Ferriskey), Some("ns-2")),
            deployment("unread", Some(DeploymentKind::Ferriskey), Some("ns-3")),
        ])
        .await;

        reporter_reading(control_plane, source, archiving, registry)
            .report()
            .await;
    }

    #[test]
    fn a_check_is_sent_with_its_archiving_state_or_without_it() {
        let failing = InstanceHealthCheck {
            deployment_id: DeploymentId::new("d"),
            ready: true,
            wal_archiving: Some(WalArchiving::Failing {
                reason: "ContinuousArchivingFailing".to_string(),
                message: "exit status 4".to_string(),
            }),
        };
        let unread = InstanceHealthCheck {
            wal_archiving: None,
            ..failing.clone()
        };

        assert_eq!(
            serde_json::to_value(&failing).unwrap(),
            serde_json::json!({
                "deployment_id": "d",
                "ready": true,
                "wal_archiving": {
                    "state": "failing",
                    "reason": "ContinuousArchivingFailing",
                    "message": "exit status 4"
                }
            })
        );
        assert_eq!(
            serde_json::to_value(&unread).unwrap(),
            serde_json::json!({ "deployment_id": "d", "ready": true })
        );
    }

    #[tokio::test]
    async fn one_batch_carries_every_owned_ferriskey_deployment_with_a_namespace() {
        let mut source = MockInstanceHealthSource::new();
        source.expect_is_ready().returning(|target| {
            let ready = target.deployment_id.0 == "up";
            Box::pin(async move { ready })
        });
        let mut control_plane = MockControlPlaneRepository::new();
        control_plane
            .expect_report_instance_health()
            .times(1)
            .withf(|dp_id, checks| {
                let mut checks = checks.to_vec();
                checks.sort_by(|a, b| a.deployment_id.0.cmp(&b.deployment_id.0));
                dp_id == &DataPlaneId::new("dp-1")
                    && checks
                        == vec![
                            InstanceHealthCheck {
                                deployment_id: DeploymentId::new("down"),
                                ready: false,
                                wal_archiving: Some(WalArchiving::Healthy),
                            },
                            InstanceHealthCheck {
                                deployment_id: DeploymentId::new("up"),
                                ready: true,
                                wal_archiving: Some(WalArchiving::Healthy),
                            },
                        ]
            })
            .returning(|_, _| Box::pin(async { Ok(()) }));
        let registry = registry(&[
            deployment("up", Some(DeploymentKind::Ferriskey), Some("ns-up")),
            deployment("down", Some(DeploymentKind::Ferriskey), Some("ns-down")),
        ])
        .await;

        reporter(control_plane, source, registry).report().await;
    }

    #[tokio::test]
    async fn keycloak_and_namespaceless_deployments_are_not_checked_nor_reported() {
        let mut source = MockInstanceHealthSource::new();
        source
            .expect_is_ready()
            .times(1)
            .returning(|_| Box::pin(async { true }));
        let mut control_plane = MockControlPlaneRepository::new();
        control_plane
            .expect_report_instance_health()
            .times(1)
            .withf(|_, checks| {
                checks
                    == [InstanceHealthCheck {
                        deployment_id: DeploymentId::new("fk"),
                        ready: true,
                        wal_archiving: Some(WalArchiving::Healthy),
                    }]
            })
            .returning(|_, _| Box::pin(async { Ok(()) }));
        let registry = registry(&[
            deployment("fk", Some(DeploymentKind::Ferriskey), Some("ns")),
            deployment("kc", Some(DeploymentKind::Keycloak), Some("ns")),
            deployment("bare", Some(DeploymentKind::Ferriskey), None),
            deployment("unknown", None, Some("ns")),
        ])
        .await;

        reporter(control_plane, source, registry).report().await;
    }

    #[tokio::test]
    async fn an_empty_batch_sends_nothing() {
        let source = MockInstanceHealthSource::new();
        let mut control_plane = MockControlPlaneRepository::new();
        control_plane.expect_report_instance_health().never();
        let registry =
            registry(&[deployment("kc", Some(DeploymentKind::Keycloak), Some("ns"))]).await;

        reporter(control_plane, source, registry).report().await;
    }

    #[tokio::test]
    async fn a_refused_batch_is_swallowed() {
        let mut source = MockInstanceHealthSource::new();
        source
            .expect_is_ready()
            .returning(|_| Box::pin(async { true }));
        let mut control_plane = MockControlPlaneRepository::new();
        control_plane
            .expect_report_instance_health()
            .times(1)
            .returning(|_, _| {
                Box::pin(async {
                    Err(HeraldError::ControlPlane {
                        message: "404".to_string(),
                    })
                })
            });
        let registry = registry(&[deployment(
            "fk",
            Some(DeploymentKind::Ferriskey),
            Some("ns"),
        )])
        .await;

        reporter(control_plane, source, registry).report().await;
    }
}
