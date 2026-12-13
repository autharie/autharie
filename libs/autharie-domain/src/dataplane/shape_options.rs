use std::future::Future;

use autharie_auth::Identity;

use crate::{
    CoreError,
    dataplane::{
        ports::DataPlaneRepository,
        shape::{PlatformNodeCatalog, ShapeOptions},
        value_objects::{PlatformBuilds, Region},
    },
    platform::{PlatformRight, ports::PlatformPolicy},
};

pub trait ShapeOptionsService: Send + Sync {
    fn shape_options(
        &self,
        identity: Identity,
        region: Region,
    ) -> impl Future<Output = Result<ShapeOptions, CoreError>> + Send;
}

pub struct ShapeOptionsServiceImpl<DP, P, C>
where
    DP: DataPlaneRepository,
    P: PlatformPolicy,
    C: PlatformNodeCatalog,
{
    dataplane_repository: DP,
    policy: P,
    catalog: C,
    platform_builds: PlatformBuilds,
}

impl<DP, P, C> ShapeOptionsServiceImpl<DP, P, C>
where
    DP: DataPlaneRepository,
    P: PlatformPolicy,
    C: PlatformNodeCatalog,
{
    pub fn new(
        dataplane_repository: DP,
        policy: P,
        catalog: C,
        platform_builds: PlatformBuilds,
    ) -> Self {
        Self {
            dataplane_repository,
            policy,
            catalog,
            platform_builds,
        }
    }
}

impl<DP, P, C> ShapeOptionsService for ShapeOptionsServiceImpl<DP, P, C>
where
    DP: DataPlaneRepository,
    P: PlatformPolicy,
    C: PlatformNodeCatalog,
{
    async fn shape_options(
        &self,
        identity: Identity,
        region: Region,
    ) -> Result<ShapeOptions, CoreError> {
        self.policy
            .require(identity, PlatformRight::ViewEstate)
            .await?;

        let PlatformBuilds::Available(shapes) = &self.platform_builds else {
            return Err(CoreError::ProvisioningUnavailable {
                reason: "platform clusters are not configured on this installation".to_string(),
            });
        };

        let offered = self.catalog.node_types(&region).await?;
        let node_types = shapes
            .limits
            .node_types
            .iter()
            .filter_map(|allowed| offered.iter().find(|offer| offer.name == *allowed))
            .cloned()
            .collect();

        Ok(ShapeOptions {
            limits: shapes.limits.clone(),
            launch: shapes.launch.clone(),
            starter: shapes.starter.clone(),
            node_types,
            nodes_in_use: self.dataplane_repository.nodes_in_use().await?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        dataplane::{
            cloud_provider::Money,
            ports::MockDataPlaneRepository,
            shape::{
                ClusterShape, MockPlatformNodeCatalog, NodeTypeOffer, PlatformShapes, ShapeLimits,
            },
        },
        platform::fixtures::Granting,
    };

    fn identity() -> Identity {
        Identity::Client(autharie_auth::Client {
            id: "id".to_string(),
            client_id: "somebody".to_string(),
            roles: vec![],
            scopes: vec![],
            act: None,
        })
    }

    fn offer(name: &str, price: u64) -> NodeTypeOffer {
        NodeTypeOffer {
            name: name.to_string(),
            cpu_millis: 3_000,
            memory_mib: 4_096,
            monthly_price: Money::new(price),
        }
    }

    fn available() -> PlatformBuilds {
        PlatformBuilds::Available(
            PlatformShapes::new(
                ShapeLimits {
                    node_types: vec!["DEV1-M".to_string(), "DEV1-L".to_string()],
                    min_nodes: 1,
                    max_nodes: 3,
                    max_volume_gib: 100,
                    fleet_max_nodes: 6,
                },
                ClusterShape::new("DEV1-M", 1, 3, 100).expect("a shape"),
                ClusterShape::new("DEV1-M", 2, 2, 40).expect("a shape"),
                ClusterShape::new("DEV1-M", 1, 1, 20).expect("a shape"),
            )
            .expect("defaults within the limits"),
        )
    }

    fn catalog() -> MockPlatformNodeCatalog {
        let mut catalog = MockPlatformNodeCatalog::new();
        catalog.expect_node_types().returning(|_| {
            Box::pin(async {
                Ok(vec![
                    offer("GP1-S", 9_000),
                    offer("DEV1-L", 3_600),
                    offer("DEV1-M", 1_800),
                ])
            })
        });
        catalog
    }

    fn planes(in_use: u32) -> MockDataPlaneRepository {
        let mut planes = MockDataPlaneRepository::new();
        planes
            .expect_nodes_in_use()
            .returning(move || Box::pin(async move { Ok(in_use) }));
        planes
    }

    /// @spec-shape-15
    #[tokio::test]
    async fn the_options_list_only_the_allowed_node_types_with_the_limits_and_the_fleet_use() {
        let service = ShapeOptionsServiceImpl::new(
            planes(4),
            Granting::only(PlatformRight::ViewEstate),
            catalog(),
            available(),
        );

        let options = service
            .shape_options(identity(), Region::new("fr-par"))
            .await
            .expect("listed");

        let names: Vec<&str> = options.node_types.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, ["DEV1-M", "DEV1-L"]);
        assert_eq!(options.node_types[1].monthly_price, Money::new(3_600));
        assert_eq!(options.limits.fleet_max_nodes, 6);
        assert_eq!(options.nodes_in_use, 4);
        assert_eq!(options.launch.max_nodes, 3);
        assert_eq!(options.starter.min_nodes, 2);
    }

    /// @spec-shape-15
    #[tokio::test]
    async fn the_options_need_the_right_to_see_the_estate() {
        let service = ShapeOptionsServiceImpl::new(
            MockDataPlaneRepository::new(),
            Granting::nothing(),
            MockPlatformNodeCatalog::new(),
            available(),
        );

        let refused = service
            .shape_options(identity(), Region::new("fr-par"))
            .await
            .expect_err("no right");

        assert!(
            matches!(refused, CoreError::MissingPlatformRight { .. }),
            "{refused}"
        );
    }

    #[tokio::test]
    async fn without_platform_clusters_there_are_no_options() {
        let service = ShapeOptionsServiceImpl::new(
            MockDataPlaneRepository::new(),
            Granting::only(PlatformRight::ViewEstate),
            MockPlatformNodeCatalog::new(),
            PlatformBuilds::Unavailable,
        );

        let refused = service
            .shape_options(identity(), Region::new("fr-par"))
            .await
            .expect_err("nothing configured");

        assert!(
            matches!(refused, CoreError::ProvisioningUnavailable { .. }),
            "{refused}"
        );
    }
}
