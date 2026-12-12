use std::future::Future;

use autharie_auth::Identity;
use chrono::Utc;
use serde_json::json;
use uuid::Uuid;

use crate::{
    CoreError,
    audit::{
        AuditChange,
        fleet::{
            FleetAuditAction, FleetAuditEntry, FleetAuditEntryId, FleetTarget,
            ports::FleetAuditRepository, service::fleet_actor,
        },
    },
    dataplane::{
        cluster_profile::ProfileError,
        entities::DataPlane,
        ports::DataPlaneRepository,
        shape::{ClusterShape, NodeTypeOffer, PlatformNodeCatalog, ReshapeError},
        value_objects::{DataPlaneId, DeploymentResources, PlaneLoad, PlatformBuilds},
    },
    deployments::DeploymentId,
    generate_uuid_v7,
    platform::{PlatformRight, ports::PlatformPolicy},
};

pub trait ReshapeService: Send + Sync {
    fn reshape_dataplane(
        &self,
        identity: Identity,
        id: DataPlaneId,
        shape: ClusterShape,
    ) -> impl Future<Output = Result<DataPlane, CoreError>> + Send;
}

pub struct ReshapeServiceImpl<DP, P, C, F>
where
    DP: DataPlaneRepository,
    P: PlatformPolicy,
    C: PlatformNodeCatalog,
    F: FleetAuditRepository,
{
    dataplane_repository: DP,
    policy: P,
    catalog: C,
    fleet_audit: F,
    platform_builds: PlatformBuilds,
}

impl<DP, P, C, F> ReshapeServiceImpl<DP, P, C, F>
where
    DP: DataPlaneRepository,
    P: PlatformPolicy,
    C: PlatformNodeCatalog,
    F: FleetAuditRepository,
{
    pub fn new(
        dataplane_repository: DP,
        policy: P,
        catalog: C,
        fleet_audit: F,
        platform_builds: PlatformBuilds,
    ) -> Self {
        Self {
            dataplane_repository,
            policy,
            catalog,
            fleet_audit,
            platform_builds,
        }
    }

    async fn ensure_it_holds_what_is_placed(
        &self,
        plane: &DataPlane,
        shape: &ClusterShape,
    ) -> Result<(), CoreError> {
        let Some(load) = self
            .dataplane_repository
            .load_excluding(&plane.id, &DeploymentId(Uuid::nil()))
            .await?
        else {
            return Err(CoreError::DataPlaneNotFound { id: plane.id });
        };

        let offered = self.catalog.node_types(&plane.region).await?;
        let node = offered
            .iter()
            .find(|offer| offer.name == shape.node_type)
            .ok_or_else(|| ProfileError::NodeTypeUnavailable {
                node_type: shape.node_type.clone(),
            })?;

        match shortfall(&load, node, shape) {
            Some(reason) => Err(ReshapeError::TooSmall { reason }.into()),
            None => Ok(()),
        }
    }
}

fn shortfall(load: &PlaneLoad, node: &NodeTypeOffer, shape: &ClusterShape) -> Option<String> {
    let cpu_millis = u64::from(node.cpu_millis) * u64::from(shape.max_nodes);
    let memory_mib = u64::from(node.memory_mib) * u64::from(shape.max_nodes);
    let storage_gib = u64::from(shape.volume_gib);
    let DeploymentResources {
        cpu_millis: used_cpu,
        memory_mib: used_memory,
        storage_gib: used_storage,
    } = load.used;

    [
        ("cpu", "m", cpu_millis, used_cpu),
        ("memory", " MiB", memory_mib, used_memory),
        ("storage", " GiB", storage_gib, used_storage),
    ]
    .into_iter()
    .find(|(_, _, capacity, used)| capacity < &u64::from(*used))
    .map(|(what, unit, capacity, used)| {
        format!("{what} would be {capacity}{unit} while {used}{unit} is already placed")
    })
}

impl<DP, P, C, F> ReshapeService for ReshapeServiceImpl<DP, P, C, F>
where
    DP: DataPlaneRepository,
    P: PlatformPolicy,
    C: PlatformNodeCatalog,
    F: FleetAuditRepository,
{
    async fn reshape_dataplane(
        &self,
        identity: Identity,
        id: DataPlaneId,
        shape: ClusterShape,
    ) -> Result<DataPlane, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let PlatformBuilds::Available(shapes) = &self.platform_builds else {
            return Err(CoreError::ProvisioningUnavailable {
                reason: "platform clusters are not configured on this installation".to_string(),
            });
        };

        let mut plane = self
            .dataplane_repository
            .find_by_id(&id)
            .await?
            .ok_or(CoreError::DataPlaneNotFound { id })?;

        shapes.limits.admit(&shape)?;

        let applied = plane.shape.clone();
        plane.request_reshape(shape.clone())?;

        let growth = shape
            .max_nodes
            .saturating_sub(applied.as_ref().map_or(0, |applied| applied.max_nodes));
        shapes
            .limits
            .admit_in_fleet(self.dataplane_repository.nodes_in_use().await?, growth)?;

        self.ensure_it_holds_what_is_placed(&plane, &shape).await?;

        self.dataplane_repository.save(&plane).await?;

        self.fleet_audit
            .append(FleetAuditEntry::record(
                FleetAuditEntryId(generate_uuid_v7()),
                fleet_actor(&identity),
                FleetAuditAction::DataPlaneReshapeRequested,
                FleetTarget::DataPlane { id: plane.id },
                Some(AuditChange::new(
                    json!({ "shape": applied }),
                    json!({ "shape": shape }),
                )?),
                Utc::now(),
            ))
            .await?;

        Ok(plane)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dataplane::{cloud_provider::Money, value_objects::Capacity};

    fn node() -> NodeTypeOffer {
        NodeTypeOffer {
            name: "DEV1-M".to_string(),
            cpu_millis: 3_000,
            memory_mib: 4_096,
            monthly_price: Money::new(1_800),
        }
    }

    fn load(cpu_millis: u32, memory_mib: u32, storage_gib: u32) -> PlaneLoad {
        PlaneLoad {
            capacity: Capacity::new(1_000, 1_024, 10).expect("a capacity"),
            used: DeploymentResources {
                cpu_millis,
                memory_mib,
                storage_gib,
            },
        }
    }

    fn shape(max_nodes: u32, volume_gib: u32) -> ClusterShape {
        ClusterShape::new("DEV1-M", 1, max_nodes, volume_gib).expect("a shape")
    }

    #[test]
    fn a_shape_that_holds_what_is_placed_has_no_shortfall() {
        assert_eq!(
            shortfall(&load(3_000, 4_096, 50), &node(), &shape(1, 50)),
            None
        );
    }

    #[test]
    fn each_dimension_can_be_the_one_that_is_too_small() {
        let cpu = shortfall(&load(3_001, 1, 1), &node(), &shape(1, 50)).expect("short");
        let memory = shortfall(&load(1, 8_193, 1), &node(), &shape(2, 50)).expect("short");
        let storage = shortfall(&load(1, 1, 51), &node(), &shape(3, 50)).expect("short");

        assert!(cpu.starts_with("cpu"), "{cpu}");
        assert!(memory.starts_with("memory"), "{memory}");
        assert!(storage.starts_with("storage"), "{storage}");
    }
}
