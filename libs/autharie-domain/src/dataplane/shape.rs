use std::future::Future;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{
    CoreError,
    dataplane::{blueprint::ClusterBlueprint, cloud_provider::Money, value_objects::Region},
};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ShapeError {
    #[error("node_type '{node_type}' is not allowed here, choose one of: {allowed}")]
    NodeTypeNotAllowed { node_type: String, allowed: String },

    #[error("{field} {value} is outside the allowed {allowed_min} to {allowed_max} nodes")]
    NodeBounds {
        field: &'static str,
        value: u32,
        allowed_min: u32,
        allowed_max: u32,
    },

    #[error("volume_gib {volume_gib} is above the {max_volume_gib} GiB allowed")]
    Volume {
        volume_gib: u32,
        max_volume_gib: u32,
    },

    #[error("{field} {reason}")]
    Malformed {
        field: &'static str,
        reason: &'static str,
    },

    #[error(
        "the platform clusters may reach {cap} nodes together, {in_use} are in use and {adding} more were asked for"
    )]
    FleetCapReached { cap: u32, in_use: u32, adding: u32 },

    #[error("the {blueprint} default is outside the chart limits: {reason}")]
    DefaultOutsideLimits {
        blueprint: &'static str,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReshapeError {
    #[error("only a data plane the platform built has a shape to change")]
    NotPlatformBuilt,

    #[error(
        "a shape can only be changed while the data plane is active or draining, it is {status}"
    )]
    NotActive { status: String },

    #[error("a change of shape is already waiting to be applied")]
    AlreadyPending,

    #[error("the new shape cannot hold what is already placed on this data plane: {reason}")]
    TooSmall { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ClusterShape {
    pub node_type: String,
    pub min_nodes: u32,
    pub max_nodes: u32,
    pub volume_gib: u32,
}

impl ClusterShape {
    pub fn new(
        node_type: impl Into<String>,
        min_nodes: u32,
        max_nodes: u32,
        volume_gib: u32,
    ) -> Result<Self, ShapeError> {
        let node_type = node_type.into();
        if node_type.trim().is_empty() {
            return Err(ShapeError::Malformed {
                field: "node_type",
                reason: "must not be empty",
            });
        }
        if min_nodes < 1 {
            return Err(ShapeError::Malformed {
                field: "min_nodes",
                reason: "must be at least 1",
            });
        }
        if max_nodes < min_nodes {
            return Err(ShapeError::Malformed {
                field: "max_nodes",
                reason: "must not be below min_nodes",
            });
        }
        if volume_gib < 1 {
            return Err(ShapeError::Malformed {
                field: "volume_gib",
                reason: "must be at least 1",
            });
        }

        Ok(Self {
            node_type,
            min_nodes,
            max_nodes,
            volume_gib,
        })
    }

    pub fn autoscaling(&self) -> bool {
        self.min_nodes < self.max_nodes
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ShapeLimits {
    pub node_types: Vec<String>,
    pub min_nodes: u32,
    pub max_nodes: u32,
    pub max_volume_gib: u32,
    pub fleet_max_nodes: u32,
}

impl ShapeLimits {
    pub fn admit(&self, shape: &ClusterShape) -> Result<(), ShapeError> {
        if !self.node_types.contains(&shape.node_type) {
            return Err(ShapeError::NodeTypeNotAllowed {
                node_type: shape.node_type.clone(),
                allowed: self.node_types.join(", "),
            });
        }

        let bounds = |field: &'static str, value: u32| ShapeError::NodeBounds {
            field,
            value,
            allowed_min: self.min_nodes,
            allowed_max: self.max_nodes,
        };
        if shape.min_nodes < self.min_nodes || shape.min_nodes > self.max_nodes {
            return Err(bounds("min_nodes", shape.min_nodes));
        }
        if shape.max_nodes < self.min_nodes || shape.max_nodes > self.max_nodes {
            return Err(bounds("max_nodes", shape.max_nodes));
        }

        if shape.volume_gib > self.max_volume_gib {
            return Err(ShapeError::Volume {
                volume_gib: shape.volume_gib,
                max_volume_gib: self.max_volume_gib,
            });
        }

        Ok(())
    }

    pub fn admit_in_fleet(&self, in_use: u32, adding: u32) -> Result<(), ShapeError> {
        if in_use.saturating_add(adding) > self.fleet_max_nodes {
            return Err(ShapeError::FleetCapReached {
                cap: self.fleet_max_nodes,
                in_use,
                adding,
            });
        }

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformShapes {
    pub limits: ShapeLimits,
    pub launch: ClusterShape,
    pub starter: ClusterShape,
    pub dev: ClusterShape,
    pub regions: Vec<Region>,
}

impl PlatformShapes {
    pub fn new(
        limits: ShapeLimits,
        launch: ClusterShape,
        starter: ClusterShape,
        dev: ClusterShape,
    ) -> Result<Self, ShapeError> {
        for (blueprint, shape) in [
            (ClusterBlueprint::Launch, &launch),
            (ClusterBlueprint::Starter, &starter),
            (ClusterBlueprint::Dev, &dev),
        ] {
            limits
                .admit(shape)
                .map_err(|error| ShapeError::DefaultOutsideLimits {
                    blueprint: blueprint.as_str(),
                    reason: error.to_string(),
                })?;
        }

        Ok(Self {
            limits,
            launch,
            starter,
            dev,
            regions: Vec::new(),
        })
    }

    pub fn with_regions(mut self, regions: Vec<Region>) -> Self {
        self.regions = regions;
        self
    }

    pub fn builds_in(&self, region: &Region) -> bool {
        self.regions.contains(region)
    }

    pub fn default_for(&self, blueprint: ClusterBlueprint) -> &ClusterShape {
        match blueprint {
            ClusterBlueprint::Launch => &self.launch,
            ClusterBlueprint::Starter => &self.starter,
            ClusterBlueprint::Dev => &self.dev,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct NodeTypeOffer {
    pub name: String,
    pub cpu_millis: u32,
    pub memory_mib: u32,
    pub monthly_price: Money,
}

#[cfg_attr(test, mockall::automock)]
pub trait PlatformNodeCatalog: Send + Sync {
    fn node_types(
        &self,
        region: &Region,
    ) -> impl Future<Output = Result<Vec<NodeTypeOffer>, CoreError>> + Send;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ShapeOptions {
    pub limits: ShapeLimits,
    pub launch: ClusterShape,
    pub starter: ClusterShape,
    pub node_types: Vec<NodeTypeOffer>,
    pub nodes_in_use: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> ShapeLimits {
        ShapeLimits {
            node_types: vec!["DEV1-M".to_string(), "DEV1-L".to_string()],
            min_nodes: 1,
            max_nodes: 3,
            max_volume_gib: 100,
            fleet_max_nodes: 6,
        }
    }

    fn shape(node_type: &str, min: u32, max: u32, volume: u32) -> ClusterShape {
        ClusterShape {
            node_type: node_type.to_string(),
            min_nodes: min,
            max_nodes: max,
            volume_gib: volume,
        }
    }

    #[test]
    fn a_shape_needs_at_least_one_node_and_one_gib() {
        assert!(ClusterShape::new("DEV1-M", 1, 1, 1).is_ok());
        for (min, max, volume, field) in [
            (0, 2, 10, "min_nodes"),
            (3, 2, 10, "max_nodes"),
            (1, 2, 0, "volume_gib"),
        ] {
            let refused = ClusterShape::new("DEV1-M", min, max, volume).expect_err("refused");
            assert!(
                matches!(refused, ShapeError::Malformed { field: named, .. } if named == field),
                "{refused}"
            );
        }
    }

    #[test]
    fn a_shape_autoscales_only_between_two_bounds() {
        assert!(shape("DEV1-M", 1, 3, 10).autoscaling());
        assert!(!shape("DEV1-M", 2, 2, 10).autoscaling());
    }

    /// @spec-shape-3
    #[test]
    fn limits_name_the_field_that_is_outside() {
        let limits = limits();
        assert_eq!(limits.admit(&shape("DEV1-L", 1, 2, 50)), Ok(()));

        let cases = [
            (shape("GP1-S", 1, 2, 50), "node_type"),
            (shape("DEV1-M", 1, 4, 50), "max_nodes"),
            (shape("DEV1-M", 4, 4, 50), "min_nodes"),
            (shape("DEV1-M", 1, 2, 200), "volume_gib"),
        ];
        for (candidate, field) in cases {
            let refused = limits.admit(&candidate).expect_err("outside the limits");
            assert!(refused.to_string().contains(field), "{refused}");
        }
    }

    /// @spec-shape-4
    #[test]
    fn the_fleet_cap_counts_what_is_in_use_and_what_is_added() {
        let limits = limits();

        assert_eq!(limits.admit_in_fleet(4, 2), Ok(()));
        assert_eq!(
            limits.admit_in_fleet(5, 2),
            Err(ShapeError::FleetCapReached {
                cap: 6,
                in_use: 5,
                adding: 2
            })
        );
        assert_eq!(limits.admit_in_fleet(6, 0), Ok(()));
    }

    /// @spec-shape-18
    #[test]
    fn defaults_outside_the_limits_are_refused_naming_the_value() {
        let refused = PlatformShapes::new(
            limits(),
            shape("DEV1-M", 1, 10, 100),
            shape("DEV1-M", 2, 2, 40),
            shape("DEV1-M", 1, 1, 20),
        )
        .expect_err("a default above the limit");

        let message = refused.to_string();
        assert!(message.contains("launch"), "{message}");
        assert!(message.contains("max_nodes 10"), "{message}");

        assert!(
            PlatformShapes::new(
                limits(),
                shape("DEV1-M", 1, 3, 100),
                shape("DEV1-M", 2, 2, 40),
                shape("DEV1-M", 1, 1, 20)
            )
            .is_ok()
        );
    }
}
