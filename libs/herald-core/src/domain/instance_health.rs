use std::sync::Arc;

use futures::future::join_all;
use serde::Serialize;
use tracing::warn;

use crate::domain::deployment_registry::DeploymentRegistry;
use crate::domain::entities::dataplane::DataPlaneId;
use crate::domain::entities::deployment::{DeploymentId, DeploymentKind};
use crate::domain::ports::{ControlPlaneRepository, InstanceHealthSource};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstanceHealthCheck {
    pub deployment_id: DeploymentId,
    pub ready: bool,
}

pub struct InstanceHealthReporter<CP, S>
where
    CP: ControlPlaneRepository,
    S: InstanceHealthSource,
{
    control_plane: Arc<CP>,
    source: Arc<S>,
    registry: DeploymentRegistry,
    dataplane_id: DataPlaneId,
}

impl<CP, S> InstanceHealthReporter<CP, S>
where
    CP: ControlPlaneRepository,
    S: InstanceHealthSource,
{
    pub fn new(
        control_plane: Arc<CP>,
        source: Arc<S>,
        registry: DeploymentRegistry,
        dataplane_id: DataPlaneId,
    ) -> Self {
        Self {
            control_plane,
            source,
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
                    InstanceHealthCheck {
                        deployment_id: target.deployment_id.clone(),
                        ready: self.source.is_ready(target).await,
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
    use crate::domain::ports::{MockControlPlaneRepository, MockInstanceHealthSource};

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

    fn reporter(
        control_plane: MockControlPlaneRepository,
        source: MockInstanceHealthSource,
        registry: DeploymentRegistry,
    ) -> InstanceHealthReporter<MockControlPlaneRepository, MockInstanceHealthSource> {
        InstanceHealthReporter::new(
            Arc::new(control_plane),
            Arc::new(source),
            registry,
            DataPlaneId::new("dp-1"),
        )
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
                            },
                            InstanceHealthCheck {
                                deployment_id: DeploymentId::new("up"),
                                ready: true,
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
