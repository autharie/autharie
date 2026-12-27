use std::{borrow::Cow, collections::HashMap, net::IpAddr};

use autharie_domain::{
    CoreError,
    dataplane::{
        blueprint::ClusterBlueprint,
        bootstrap::{BootstrapRequest, BootstrapTarget, ClusterBootstrapper},
        cluster_profile::{ClusterProfile, ProfileError},
        credential::{CloudCredentialId, CloudCredentialStore, CredentialError, SecretString},
        herald_identity::HeraldBinding,
        inventory::{ClusterInventory, ProvisionedResource, ResourceKind},
        ports::DataPlaneRepository,
        provisioner::{
            ClusterProvisioner, ProvisionError, ProvisionRequest, ProvisionTarget,
            ProvisionedCluster,
        },
        shape::ClusterShape,
        value_objects::{Capacity, DataPlaneAllocation, DataPlaneId, Region},
    },
    generate_uuid_v7,
    organisation::OrganisationId,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::time::sleep;
use tracing::{info, warn};

use crate::{
    config::{PlatformClusters, ScalewayConfig},
    error::{ApiError, ScalewayError},
    http::{Http, Session},
    layout::Layout,
    listing::{Listing, plane_tag},
    models::{
        Cluster, ClusterTypeList, Gateway, GatewayIp, GatewayNetwork, GatewayTypeList, Pool,
        PrivateNetwork, SecurityGroup, SecurityGroupRuleList, ServerType, Status, VersionList,
    },
};

const MIB: u64 = 1024 * 1024;
const STATUS_READY: &str = "ready";
const STATUS_DELETED: &str = "deleted";
const STATUS_DELETING: &str = "deleting";
const STATUS_FAILED: &str = "failed";
const STATUS_GATEWAY_RUNNING: &str = "running";
const CLUSTER_TYPE_SHORTAGE: &str = "shortage";
const POOL_NAME: &str = "autharie-pool";
const ADOPT_ATTEMPTS: u32 = 4;
const NODE_INGRESS_PORTS: [u16; 2] = [80, 443];

pub struct ScalewayProvisioner<S, I, R, B> {
    http: Http,
    config: ScalewayConfig,
    credentials: S,
    inventory: I,
    data_planes: R,
    bootstrapper: B,
}

enum Account {
    Customer(CloudCredentialId),
    Platform,
}

struct Build<'a> {
    id: &'a DataPlaneId,
    region: &'a Region,
    owner: Option<OrganisationId>,
    target: BootstrapTarget,
    name: String,
    tags: [String; 2],
}

impl<'a> Build<'a> {
    fn new(
        id: &'a DataPlaneId,
        region: &'a Region,
        owner: Option<OrganisationId>,
        target: BootstrapTarget,
    ) -> Self {
        Self {
            id,
            region,
            owner,
            target,
            name: format!("autharie-{id}"),
            tags: tags_for(id),
        }
    }
}

fn tags_for(id: &DataPlaneId) -> [String; 2] {
    ["autharie".to_string(), plane_tag(id)]
}

struct Creation<'a> {
    what: &'static str,
    path: String,
    body: &'a Value,
    /// The key the created resource is wrapped in, when the answer wraps it.
    envelope: Option<&'static str>,
    siblings: Listing,
}

struct PoolSpec<'a> {
    node_type: &'a str,
    size: u32,
    bounds: Option<(u32, u32)>,
    private_nodes: bool,
    security_group: Option<&'a str>,
}

struct PlatformSpec<'a> {
    gateway_type: &'a str,
    control_plane: &'a str,
    shape: &'a ClusterShape,
}

struct LivePools {
    /// The pool to work from: the one that already has the wanted node type if
    /// there is one.
    resource: ProvisionedResource,
    pool: Pool,
    /// Removed once the wanted pool is ready, never before.
    others: Vec<ProvisionedResource>,
}

struct PoolHome<'a> {
    cluster_id: &'a str,
    security_group: Option<&'a str>,
}

struct Built {
    herald: HeraldBinding,
    egress_address: Option<IpAddr>,
    gateway_address: Option<String>,
}

impl<S, I, R, B> ScalewayProvisioner<S, I, R, B>
where
    S: CloudCredentialStore,
    I: ClusterInventory,
    R: DataPlaneRepository,
    B: ClusterBootstrapper,
{
    pub fn new(
        config: ScalewayConfig,
        credentials: S,
        inventory: I,
        data_planes: R,
        bootstrapper: B,
    ) -> Result<Self, ScalewayError> {
        Ok(Self {
            http: Http::new(&config)?,
            config,
            credentials,
            inventory,
            data_planes,
            bootstrapper,
        })
    }

    async fn open(&self, credential_id: &CloudCredentialId) -> Result<Session<'_>, CoreError> {
        let secret = self.credentials.get_for_provisioning(credential_id).await?;
        Ok(Session::open(&self.http, &secret)?)
    }

    fn platform(&self) -> Result<&PlatformClusters, CoreError> {
        self.config
            .platform
            .as_ref()
            .ok_or_else(|| CoreError::ProvisioningUnavailable {
                reason: "platform clusters are not configured on this installation".to_string(),
            })
    }

    async fn session(&self, account: &Account) -> Result<Session<'_>, CoreError> {
        match account {
            Account::Customer(credential_id) => self.open(credential_id).await,
            Account::Platform => Ok(Session::platform(&self.http, &self.platform()?.account)?),
        }
    }

    async fn locate(&self, id: &DataPlaneId) -> Result<(Account, Region), CoreError> {
        let data_plane = self
            .data_planes
            .find_by_id(id)
            .await?
            .ok_or(CoreError::DataPlaneNotFound { id: *id })?;
        let account = match (data_plane.allocation, data_plane.blueprint) {
            (DataPlaneAllocation::Customer { credential_id, .. }, _) => {
                Account::Customer(credential_id)
            }
            (DataPlaneAllocation::Exclusive { .. }, _) | (DataPlaneAllocation::Shared, Some(_)) => {
                Account::Platform
            }
            _ => {
                return Err(CoreError::InternalError(format!(
                    "data plane {id} was not built by the scaleway provisioner"
                )));
            }
        };
        Ok((account, data_plane.region))
    }

    async fn capacity(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        node_type: &str,
        nodes: u32,
        storage_gib: u32,
    ) -> Result<Capacity, CoreError> {
        let servers = session
            .server_types(&layout.server_types())
            .await
            .map_err(|error| failure("read node types", error))?;
        capacity_of(&servers, node_type, nodes, storage_gib)
    }

    async fn record_created(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        data_plane_id: &DataPlaneId,
        resource: ProvisionedResource,
    ) -> Result<(), CoreError> {
        match self.inventory.record(data_plane_id, &resource).await {
            Ok(()) => Ok(()),
            Err(error) => {
                if let Err(cleanup) = self.delete_resource(session, layout, &resource).await {
                    warn!(
                        kind = resource.kind.as_str(),
                        provider_id = %resource.provider_id,
                        error = %cleanup,
                        "a resource created but not recorded could not be deleted"
                    );
                }
                Err(error)
            }
        }
    }

    /// Creates a resource, or takes over the one an earlier attempt created
    /// without being able to record it.
    async fn create_or_adopt<T: DeserializeOwned>(
        &self,
        session: &Session<'_>,
        data_plane_id: &DataPlaneId,
        creation: Creation<'_>,
    ) -> Result<T, CoreError> {
        let Creation {
            what,
            path,
            body,
            envelope,
            siblings,
        } = creation;
        let step = format!("create the {what}");

        let existing = siblings
            .fetch(session)
            .await
            .map_err(|error| failure(&format!("look for the {what}"), error))?;
        let created = if let Some(found) = existing.into_iter().next() {
            warn!(%data_plane_id, what, "adopting a resource an earlier attempt created");
            found
        } else {
            match session.post::<Value, _>(&path, body).await {
                Ok(mut answer) => match envelope {
                    Some(key) => answer[key].take(),
                    None => answer,
                },
                Err(error) if error.is_transient() => {
                    let Some(found) = self.find_unanswered(session, what, &siblings).await else {
                        return Err(failure(&step, error));
                    };
                    warn!(%data_plane_id, what, %error, "the creation went unanswered but the resource exists, adopting it");
                    found
                }
                Err(error) => return Err(failure(&step, error)),
            }
        };
        serde_json::from_value(created)
            .map_err(|error| failure(&step, ApiError::Decode(error.to_string())))
    }

    async fn find_unanswered(
        &self,
        session: &Session<'_>,
        what: &str,
        siblings: &Listing,
    ) -> Option<Value> {
        for attempt in 0..ADOPT_ATTEMPTS {
            if attempt > 0 {
                sleep(self.config.poll_interval).await;
            }
            match siblings.fetch(session).await {
                Ok(found) if found.is_empty() => {}
                Ok(found) => return found.into_iter().next(),
                Err(error) => {
                    warn!(what, %error, "looking for a resource whose creation went unanswered failed");
                }
            }
        }
        None
    }

    async fn create_network(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        build: &Build<'_>,
    ) -> Result<String, CoreError> {
        let network: PrivateNetwork = self
            .create_or_adopt(
                session,
                build.id,
                Creation {
                    what: "private network",
                    path: layout.private_networks(),
                    body: &json!({
                        "name": build.name,
                        "project_id": session.project_id,
                        "tags": build.tags,
                    }),
                    envelope: None,
                    siblings: Listing::private_networks(session, layout, build.id),
                },
            )
            .await?;
        self.record_created(
            session,
            layout,
            build.id,
            ProvisionedResource {
                kind: ResourceKind::PrivateNetwork,
                provider_id: network.id.clone(),
            },
        )
        .await?;
        info!(data_plane_id = %build.id, "private network created");
        Ok(network.id)
    }

    async fn build_customer(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        build: &Build<'_>,
        profile: &ClusterProfile,
    ) -> Result<Built, CoreError> {
        let network_id = self.create_network(session, layout, build).await?;
        let limits = profile.mode().limits();
        let min = u32::from(profile.min_nodes());
        let pool = PoolSpec {
            node_type: profile.node_type().as_str(),
            size: min,
            bounds: limits
                .autoscaling
                .then_some((min, u32::from(profile.max_nodes()))),
            private_nodes: false,
            security_group: None,
        };
        let (herald, _) = self
            .build_cluster(
                session,
                layout,
                build,
                &network_id,
                profile.control_plane().id.as_str(),
                &pool,
            )
            .await?;
        Ok(Built {
            herald,
            egress_address: None,
            gateway_address: None,
        })
    }

    async fn build_dev(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        build: &Build<'_>,
        control_plane: &str,
        shape: &ClusterShape,
    ) -> Result<Built, CoreError> {
        let network_id = self.create_network(session, layout, build).await?;
        let security_group = self.create_security_group(session, layout, build).await?;

        let pool = PoolSpec {
            node_type: &shape.node_type,
            size: shape.min_nodes,
            bounds: shape
                .autoscaling()
                .then_some((shape.min_nodes, shape.max_nodes)),
            private_nodes: false,
            security_group: Some(&security_group),
        };
        let (herald, cluster_id) = self
            .build_cluster(session, layout, build, &network_id, control_plane, &pool)
            .await?;
        Ok(Built {
            herald,
            egress_address: None,
            gateway_address: Some(layout.nodes_name(&cluster_id)),
        })
    }

    async fn create_security_group(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        build: &Build<'_>,
    ) -> Result<String, CoreError> {
        let SecurityGroup { id } = self
            .create_or_adopt(
                session,
                build.id,
                Creation {
                    what: "security group",
                    path: layout.security_groups(),
                    body: &json!({
                        "name": build.name,
                        "project": session.project_id,
                        "inbound_default_policy": "drop",
                        "outbound_default_policy": "accept",
                        "stateful": true,
                        "tags": build.tags,
                    }),
                    envelope: Some("security_group"),
                    siblings: Listing::security_groups(session, layout, build.id),
                },
            )
            .await?;
        self.record_created(
            session,
            layout,
            build.id,
            ProvisionedResource {
                kind: ResourceKind::SecurityGroup,
                provider_id: id.clone(),
            },
        )
        .await?;
        let opened: SecurityGroupRuleList = session
            .get(&layout.security_group_rules(&id), &[])
            .await
            .map_err(|error| failure("read the security group", error))?;
        for port in NODE_INGRESS_PORTS {
            if opened.rules.iter().any(|rule| rule.opens(port)) {
                continue;
            }
            let _: serde_json::Value = session
                .post(
                    &layout.security_group_rules(&id),
                    &json!({
                        "protocol": "TCP",
                        "direction": "inbound",
                        "action": "accept",
                        "ip_range": "0.0.0.0/0",
                        "dest_port_from": port,
                        "dest_port_to": port,
                    }),
                )
                .await
                .map_err(|error| failure("open a port on the security group", error))?;
        }
        info!(data_plane_id = %build.id, "security group created");
        Ok(id)
    }

    async fn build_platform(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        build: &Build<'_>,
        spec: &PlatformSpec<'_>,
    ) -> Result<Built, CoreError> {
        let network_id = self.create_network(session, layout, build).await?;

        let ip: GatewayIp = self
            .create_or_adopt(
                session,
                build.id,
                Creation {
                    what: "gateway address",
                    path: layout.gateway_ips(),
                    body: &json!({
                        "project_id": session.project_id,
                        "tags": build.tags,
                    }),
                    envelope: None,
                    siblings: Listing::gateway_ips(session, layout, build.id),
                },
            )
            .await?;
        self.record_created(
            session,
            layout,
            build.id,
            ProvisionedResource {
                kind: ResourceKind::GatewayIp,
                provider_id: ip.id.clone(),
            },
        )
        .await?;
        let egress_address: IpAddr = ip.address.parse().map_err(|_| {
            CoreError::InternalError(format!(
                "scaleway reserved the gateway address {} which is not an IP address",
                ip.address
            ))
        })?;
        info!(data_plane_id = %build.id, "gateway address reserved");

        let gateway: Gateway = self
            .create_or_adopt(
                session,
                build.id,
                Creation {
                    what: "public gateway",
                    path: layout.gateways(),
                    body: &json!({
                        "project_id": session.project_id,
                        "name": build.name,
                        "tags": build.tags,
                        "type": spec.gateway_type,
                        "ip_id": ip.id,
                        "enable_smtp": false,
                        "enable_bastion": false,
                    }),
                    envelope: None,
                    siblings: Listing::gateways(session, layout, build.id),
                },
            )
            .await?;
        self.record_created(
            session,
            layout,
            build.id,
            ProvisionedResource {
                kind: ResourceKind::PublicGateway,
                provider_id: gateway.id.clone(),
            },
        )
        .await?;
        self.wait_status(
            session,
            &layout.gateway(&gateway.id),
            STATUS_GATEWAY_RUNNING,
            Some(STATUS_FAILED),
            "public gateway",
        )
        .await?;
        info!(data_plane_id = %build.id, "public gateway running");

        let attachment: GatewayNetwork = self
            .create_or_adopt(
                session,
                build.id,
                Creation {
                    what: "gateway network",
                    path: layout.gateway_networks(),
                    body: &json!({
                        "gateway_id": gateway.id,
                        "private_network_id": network_id,
                        "enable_masquerade": true,
                        "push_default_route": true,
                    }),
                    envelope: None,
                    siblings: Listing::gateway_networks(layout, &gateway.id),
                },
            )
            .await?;
        self.record_created(
            session,
            layout,
            build.id,
            ProvisionedResource {
                kind: ResourceKind::GatewayNetwork,
                provider_id: attachment.id.clone(),
            },
        )
        .await?;
        self.wait_status(
            session,
            &layout.gateway_network(&attachment.id),
            STATUS_READY,
            None,
            "gateway network",
        )
        .await?;
        info!(data_plane_id = %build.id, "public gateway attached");

        let pool = PoolSpec {
            node_type: &spec.shape.node_type,
            size: spec.shape.min_nodes,
            bounds: spec
                .shape
                .autoscaling()
                .then_some((spec.shape.min_nodes, spec.shape.max_nodes)),
            private_nodes: true,
            security_group: None,
        };
        let (herald, _) = self
            .build_cluster(
                session,
                layout,
                build,
                &network_id,
                spec.control_plane,
                &pool,
            )
            .await?;
        Ok(Built {
            herald,
            egress_address: Some(egress_address),
            gateway_address: None,
        })
    }

    async fn build_cluster(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        build: &Build<'_>,
        network_id: &str,
        control_plane: &str,
        pool: &PoolSpec<'_>,
    ) -> Result<(HeraldBinding, String), CoreError> {
        let id = build.id;
        let version = self.kubernetes_version(session, layout).await?;
        let cluster: Cluster = self
            .create_or_adopt(
                session,
                id,
                Creation {
                    what: "cluster",
                    path: layout.clusters(),
                    body: &json!({
                        "name": build.name,
                        "type": control_plane,
                        "version": version,
                        "cni": self.config.cni,
                        "project_id": session.project_id,
                        "private_network_id": network_id,
                        "tags": build.tags,
                    }),
                    envelope: None,
                    siblings: Listing::clusters(session, layout, id),
                },
            )
            .await?;
        self.record_created(
            session,
            layout,
            id,
            ProvisionedResource {
                kind: ResourceKind::Cluster,
                provider_id: cluster.id.clone(),
            },
        )
        .await?;
        info!(data_plane_id = %id, "cluster created");

        let mut pool_body = json!({
            "name": POOL_NAME,
            "node_type": pool.node_type,
            "size": pool.size,
            "autoscaling": pool.bounds.is_some(),
            "autohealing": true,
            "zone": layout.zone,
            "tags": build.tags,
        });
        if let Some((min, max)) = pool.bounds {
            pool_body["min_size"] = json!(min);
            pool_body["max_size"] = json!(max);
        }
        if pool.private_nodes {
            pool_body["public_ip_disabled"] = json!(true);
        }
        if let Some(security_group) = pool.security_group {
            pool_body["security_group_id"] = json!(security_group);
        }
        let created: Pool = self
            .create_or_adopt(
                session,
                id,
                Creation {
                    what: "node pool",
                    path: layout.pools(&cluster.id),
                    body: &pool_body,
                    envelope: None,
                    siblings: Listing::pools(layout, &cluster.id, id),
                },
            )
            .await?;
        self.record_created(
            session,
            layout,
            id,
            ProvisionedResource {
                kind: ResourceKind::NodePool,
                provider_id: created.id.clone(),
            },
        )
        .await?;
        info!(data_plane_id = %id, "node pool created");

        self.wait_ready(session, layout, &cluster.id, &created.id)
            .await?;
        info!(data_plane_id = %id, "cluster ready");

        let kubeconfig = session
            .get_text(
                &format!("{}/kubeconfig", layout.cluster(&cluster.id)),
                &[("dl", "1")],
            )
            .await
            .map_err(|error| failure("download the kubeconfig", error))?;

        let binding = self
            .bootstrapper
            .bootstrap(BootstrapRequest {
                data_plane_id: *id,
                owner: build.owner,
                region: build.region.clone(),
                kubeconfig: SecretString::new(kubeconfig),
                target: build.target,
            })
            .await?;
        info!(data_plane_id = %id, "cluster bootstrapped");
        Ok((binding, cluster.id))
    }

    async fn mutualized_control_plane(
        &self,
        session: &Session<'_>,
        layout: &Layout,
    ) -> Result<String, CoreError> {
        let types: ClusterTypeList = session
            .get(&layout.cluster_types(), &[])
            .await
            .map_err(|error| failure("list the control planes", error))?;
        types
            .cluster_types
            .into_iter()
            .filter(|cluster_type| {
                !cluster_type.dedicated && cluster_type.availability != CLUSTER_TYPE_SHORTAGE
            })
            .map(|cluster_type| cluster_type.name)
            .min()
            .ok_or_else(|| {
                provider("scaleway offers no mutualized control plane in this region".to_string())
            })
    }

    async fn gateway_type<'a>(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        platform: &'a PlatformClusters,
    ) -> Result<Cow<'a, str>, CoreError> {
        if let Some(configured) = &platform.gateway_type {
            return Ok(Cow::Borrowed(configured));
        }
        let list: GatewayTypeList = session
            .get(&layout.gateway_types(), &[])
            .await
            .map_err(|error| failure("list the public gateway types", error))?;
        list.types
            .into_iter()
            .min_by_key(|gateway_type| gateway_type.bandwidth)
            .map(|gateway_type| Cow::Owned(gateway_type.name))
            .ok_or_else(|| provider("scaleway offers no public gateway type".to_string()))
    }

    async fn kubernetes_version(
        &self,
        session: &Session<'_>,
        layout: &Layout,
    ) -> Result<String, CoreError> {
        if let Some(version) = &self.config.kubernetes_version {
            return Ok(version.clone());
        }
        let list: VersionList = session
            .get(&layout.versions(), &[])
            .await
            .map_err(|error| failure("list the kubernetes versions", error))?;
        list.versions
            .into_iter()
            .max_by_key(|version| numeric_key(&version.name))
            .map(|version| version.name)
            .ok_or_else(|| provider("scaleway offers no kubernetes version".to_string()))
    }

    async fn wait_ready(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        cluster_id: &str,
        pool_id: &str,
    ) -> Result<(), CoreError> {
        for attempt in 0..self.config.poll_attempts {
            if attempt > 0 {
                sleep(self.config.poll_interval).await;
            }
            let cluster = session
                .get::<Cluster>(&layout.cluster(cluster_id), &[])
                .await;
            let pool = session.get::<Pool>(&layout.pool(pool_id), &[]).await;
            match (cluster, pool) {
                (Ok(cluster), Ok(pool))
                    if cluster.status == STATUS_READY && pool.status == STATUS_READY =>
                {
                    return Ok(());
                }
                (Ok(_), Ok(_)) => {}
                (Err(error), _) | (_, Err(error)) if error.is_transient() => {}
                (Err(error), _) | (_, Err(error)) => {
                    return Err(failure("read the cluster state", error));
                }
            }
        }
        Err(ProvisionError::NodePoolNeverConverged.into())
    }

    async fn wait_status(
        &self,
        session: &Session<'_>,
        path: &str,
        ready: &str,
        failed: Option<&str>,
        what: &str,
    ) -> Result<(), CoreError> {
        for attempt in 0..self.config.poll_attempts {
            if attempt > 0 {
                sleep(self.config.poll_interval).await;
            }
            match session.get::<Status>(path, &[]).await {
                Ok(current) if current.status == ready => return Ok(()),
                Ok(current) if failed == Some(current.status.as_str()) => {
                    return Err(provider(format!(
                        "scaleway reported the {what} as {}",
                        current.status
                    )));
                }
                Ok(_) => {}
                Err(error) if error.is_transient() => {}
                Err(error) => return Err(failure(&format!("read the {what}"), error)),
            }
        }
        Err(provider(format!("the {what} never became {ready}")))
    }

    async fn patch_platform_pool(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        cluster_id: &str,
        pool: &Pool,
        shape: &ClusterShape,
    ) -> Result<(), CoreError> {
        let mut body = json!({
            "autoscaling": shape.autoscaling(),
            "size": pool.size.max(shape.min_nodes).min(shape.max_nodes),
        });
        if shape.autoscaling() {
            body["min_size"] = json!(shape.min_nodes);
            body["max_size"] = json!(shape.max_nodes);
        }
        let _: Pool = session
            .patch(&layout.pool(&pool.id), &body)
            .await
            .map_err(|error| interrupted("resize the node pool", error))?;
        self.wait_ready(session, layout, cluster_id, &pool.id)
            .await
            .map_err(|error| unfinished("wait for the resized node pool", &error))
    }

    async fn replace_platform_pool(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        id: &DataPlaneId,
        home: &PoolHome<'_>,
        shape: &ClusterShape,
    ) -> Result<(), CoreError> {
        let token = generate_uuid_v7().simple().to_string();
        let tags = tags_for(id);
        let name = format!("{POOL_NAME}-{}", &token[token.len() - 8..]);
        let mut body = json!({
            "name": name,
            "node_type": shape.node_type,
            "size": shape.min_nodes,
            "autoscaling": shape.autoscaling(),
            "autohealing": true,
            "zone": layout.zone,
            "tags": tags,
        });
        match home.security_group {
            Some(security_group) => body["security_group_id"] = json!(security_group),
            None => body["public_ip_disabled"] = json!(true),
        }
        if shape.autoscaling() {
            body["min_size"] = json!(shape.min_nodes);
            body["max_size"] = json!(shape.max_nodes);
        }
        let created: Pool = self
            .create_or_adopt(
                session,
                id,
                Creation {
                    what: "node pool",
                    path: layout.pools(home.cluster_id),
                    body: &body,
                    envelope: None,
                    siblings: Listing::pools(layout, home.cluster_id, id).named(&name),
                },
            )
            .await?;
        let new = ProvisionedResource {
            kind: ResourceKind::NodePool,
            provider_id: created.id.clone(),
        };
        self.record_created(session, layout, id, new.clone())
            .await?;
        info!(data_plane_id = %id, "replacement node pool created");

        if let Err(error) = self
            .wait_ready(session, layout, home.cluster_id, &created.id)
            .await
        {
            warn!(data_plane_id = %id, %error, "the replacement node pool is not ready, removing it");
            self.teardown(session, layout, id, vec![new])
                .await
                .map_err(|cleanup| unfinished("remove the replacement node pool", &cleanup))?;
            return Err(error);
        }
        Ok(())
    }

    async fn live_pool(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        id: &DataPlaneId,
        cluster_id: &str,
        resources: &[ProvisionedResource],
        shape: &ClusterShape,
    ) -> Result<LivePools, CoreError> {
        let mut live = Vec::new();
        for resource in resources
            .iter()
            .filter(|resource| resource.kind == ResourceKind::NodePool)
        {
            match session
                .get::<Pool>(&layout.pool(&resource.provider_id), &[])
                .await
            {
                Ok(pool) if pool.status == STATUS_DELETING || pool.status == STATUS_DELETED => {}
                Ok(pool) => live.push((resource.clone(), pool)),
                Err(error) if error.is_not_found() => {
                    self.inventory.mark_released(id, resource).await?;
                }
                Err(error) => return Err(interrupted("read the node pool", error)),
            }
        }
        let keep = live
            .iter()
            .position(|(_, pool)| pool.node_type == shape.node_type)
            .unwrap_or(0);
        if keep >= live.len() {
            return Err(CoreError::InternalError(format!(
                "data plane {id} has no live node pool to reshape"
            )));
        }
        let (resource, pool) = live.swap_remove(keep);
        let mut others: Vec<ProvisionedResource> =
            live.into_iter().map(|(resource, _)| resource).collect();
        others.extend(
            self.record_strays(
                session,
                id,
                ResourceKind::NodePool,
                &Listing::pools(layout, cluster_id, id),
                resources,
            )
            .await
            .map_err(|error| unfinished("look for unrecorded node pools", &error))?,
        );
        Ok(LivePools {
            resource,
            pool,
            others,
        })
    }

    /// Records the resources of one kind that carry the tag of this data plane
    /// and are missing from `known`, so that a deletion that fails is retried.
    async fn record_strays(
        &self,
        session: &Session<'_>,
        id: &DataPlaneId,
        kind: ResourceKind,
        listing: &Listing,
        known: &[ProvisionedResource],
    ) -> Result<Vec<ProvisionedResource>, CoreError> {
        let found = listing
            .fetch(session)
            .await
            .map_err(|error| failure("look for unrecorded resources", error))?;
        let mut strays = Vec::new();
        for provider_id in found.iter().filter_map(|item| item["id"].as_str()) {
            let stray = ProvisionedResource {
                kind,
                provider_id: provider_id.to_string(),
            };
            if known.contains(&stray) {
                continue;
            }
            warn!(data_plane_id = %id, kind = kind.as_str(), provider_id, "found an unrecorded resource");
            self.inventory.record(id, &stray).await?;
            strays.push(stray);
        }
        Ok(strays)
    }

    async fn sweep(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        id: &DataPlaneId,
        account: &Account,
        known: &[ProvisionedResource],
    ) -> Result<Vec<ProvisionedResource>, CoreError> {
        let mut listings = vec![
            (
                ResourceKind::Cluster,
                Listing::clusters(session, layout, id),
            ),
            (
                ResourceKind::PrivateNetwork,
                Listing::private_networks(session, layout, id),
            ),
        ];
        if matches!(account, Account::Platform) {
            listings.extend([
                (
                    ResourceKind::SecurityGroup,
                    Listing::security_groups(session, layout, id),
                ),
                (
                    ResourceKind::GatewayIp,
                    Listing::gateway_ips(session, layout, id),
                ),
                (
                    ResourceKind::PublicGateway,
                    Listing::gateways(session, layout, id),
                ),
            ]);
        }
        let mut strays = Vec::new();
        for (kind, listing) in &listings {
            strays.extend(
                self.record_strays(session, id, *kind, listing, known)
                    .await?,
            );
        }
        let gateways: Vec<String> = known
            .iter()
            .chain(&strays)
            .filter(|resource| resource.kind == ResourceKind::PublicGateway)
            .map(|resource| resource.provider_id.clone())
            .collect();
        for gateway_id in gateways {
            strays.extend(
                self.record_strays(
                    session,
                    id,
                    ResourceKind::GatewayNetwork,
                    &Listing::gateway_networks(layout, &gateway_id),
                    known,
                )
                .await?,
            );
        }
        Ok(strays)
    }

    async fn teardown(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        data_plane_id: &DataPlaneId,
        mut resources: Vec<ProvisionedResource>,
    ) -> Result<(), CoreError> {
        resources.sort_by_key(|resource| match resource.kind {
            ResourceKind::NodePool => 0,
            ResourceKind::Cluster => 1,
            ResourceKind::SecurityGroup => 2,
            ResourceKind::GatewayNetwork => 3,
            ResourceKind::PublicGateway => 4,
            ResourceKind::GatewayIp => 5,
            ResourceKind::Subnet => 6,
            ResourceKind::PrivateNetwork => 7,
        });
        for resource in &resources {
            self.delete_resource(session, layout, resource).await?;
            self.inventory
                .mark_released(data_plane_id, resource)
                .await?;
            info!(
                data_plane_id = %data_plane_id,
                kind = resource.kind.as_str(),
                "resource released"
            );
        }
        Ok(())
    }

    async fn delete_resource(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        resource: &ProvisionedResource,
    ) -> Result<(), CoreError> {
        let id = resource.provider_id.as_str();
        let (path, query): (String, &[(&str, &str)]) = match resource.kind {
            ResourceKind::NodePool => (layout.pool(id), &[]),
            ResourceKind::Cluster => (layout.cluster(id), &[("with_additional_resources", "true")]),
            ResourceKind::PrivateNetwork => (layout.private_network(id), &[]),
            ResourceKind::PublicGateway => (layout.gateway(id), &[("delete_ip", "false")]),
            ResourceKind::GatewayIp => (layout.gateway_ip(id), &[]),
            ResourceKind::GatewayNetwork => (layout.gateway_network(id), &[]),
            ResourceKind::SecurityGroup => (layout.security_group(id), &[]),
            ResourceKind::Subnet => return Ok(()),
        };
        match session.delete(&path, query).await {
            Ok(()) => {}
            Err(error) if error.is_not_found() => return Ok(()),
            Err(error) => return Err(failure("delete a resource", error)),
        }
        match resource.kind {
            ResourceKind::NodePool
            | ResourceKind::Cluster
            | ResourceKind::PublicGateway
            | ResourceKind::GatewayNetwork => self.wait_gone(session, &path).await,
            ResourceKind::PrivateNetwork
            | ResourceKind::GatewayIp
            | ResourceKind::SecurityGroup
            | ResourceKind::Subnet => Ok(()),
        }
    }

    async fn wait_gone(&self, session: &Session<'_>, path: &str) -> Result<(), CoreError> {
        for attempt in 0..self.config.poll_attempts {
            if attempt > 0 {
                sleep(self.config.poll_interval).await;
            }
            match session.get::<Status>(path, &[]).await {
                Ok(current) if current.status == STATUS_DELETED => return Ok(()),
                Ok(_) => {}
                Err(error) if error.is_not_found() => return Ok(()),
                Err(error) if error.is_transient() => {}
                Err(error) => return Err(failure("wait for a deletion", error)),
            }
        }
        Err(provider(format!(
            "scaleway did not finish deleting {path} in time"
        )))
    }

    async fn release(
        &self,
        id: &DataPlaneId,
        mut resources: Vec<ProvisionedResource>,
    ) -> Result<(), CoreError> {
        let (account, region) = self.locate(id).await?;
        let session = self.session(&account).await?;
        let layout = Layout::new(&self.config, region.as_str());
        let strays = self
            .sweep(&session, &layout, id, &account, &resources)
            .await?;
        resources.extend(strays);
        self.teardown(&session, &layout, id, resources).await
    }

    async fn finish(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        id: &DataPlaneId,
        account: &Account,
        capacity: Capacity,
        outcome: Result<Built, CoreError>,
    ) -> Result<ProvisionedCluster, CoreError> {
        match outcome {
            Ok(built) => Ok(ProvisionedCluster {
                herald: built.herald,
                capacity,
                egress_address: built.egress_address,
                gateway_address: built.gateway_address,
            }),
            Err(error) => {
                warn!(data_plane_id = %id, %error, "provisioning failed, rolling back");
                self.rollback(session, layout, id, account).await;
                Err(error)
            }
        }
    }

    async fn rollback(
        &self,
        session: &Session<'_>,
        layout: &Layout,
        id: &DataPlaneId,
        account: &Account,
    ) {
        let outcome = match self.inventory.unreleased(id).await {
            Ok(mut resources) => {
                match self.sweep(session, layout, id, account, &resources).await {
                    Ok(strays) => resources.extend(strays),
                    Err(error) => {
                        warn!(data_plane_id = %id, %error, "looking for unrecorded resources failed");
                    }
                }
                self.teardown(session, layout, id, resources).await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = outcome {
            warn!(data_plane_id = %id, %error, "rollback left resources behind");
        }
    }
}

impl<S, I, R, B> ClusterProvisioner for ScalewayProvisioner<S, I, R, B>
where
    S: CloudCredentialStore,
    I: ClusterInventory,
    R: DataPlaneRepository,
    B: ClusterBootstrapper,
{
    async fn provision(&self, request: ProvisionRequest) -> Result<ProvisionedCluster, CoreError> {
        let ProvisionRequest {
            data_plane_id,
            owner,
            region,
            minimum,
            target,
        } = request;
        let layout = Layout::new(&self.config, region.as_str());
        let bootstrap_target = match &target {
            ProvisionTarget::Customer { .. } => BootstrapTarget::Customer,
            ProvisionTarget::Platform {
                provider,
                blueprint,
                ..
            } => BootstrapTarget::Platform {
                provider: *provider,
                blueprint: *blueprint,
            },
        };
        self.bootstrapper.check(bootstrap_target)?;
        let build = Build::new(&data_plane_id, &region, owner, bootstrap_target);

        match target {
            ProvisionTarget::Customer {
                credential_id,
                profile,
                ..
            } => {
                let account = Account::Customer(credential_id);
                let session = self.session(&account).await?;
                let capacity = self
                    .capacity(
                        &session,
                        &layout,
                        profile.node_type().as_str(),
                        u32::from(profile.min_nodes()),
                        minimum.storage_gib,
                    )
                    .await?;
                let outcome = self
                    .build_customer(&session, &layout, &build, &profile)
                    .await;
                self.finish(
                    &session,
                    &layout,
                    &data_plane_id,
                    &account,
                    capacity,
                    outcome,
                )
                .await
            }
            ProvisionTarget::Platform {
                blueprint, shape, ..
            } => {
                let platform = self.platform()?;
                let session = Session::platform(&self.http, &platform.account)?;
                let shape = &shape;
                let capacity = self
                    .capacity(
                        &session,
                        &layout,
                        &shape.node_type,
                        shape.max_nodes,
                        shape.volume_gib.max(minimum.storage_gib),
                    )
                    .await?;
                let control_plane = self.mutualized_control_plane(&session, &layout).await?;
                let outcome = if blueprint == ClusterBlueprint::Dev {
                    self.build_dev(&session, &layout, &build, &control_plane, shape)
                        .await
                } else {
                    let gateway_type = self.gateway_type(&session, &layout, platform).await?;
                    let spec = PlatformSpec {
                        gateway_type: &gateway_type,
                        control_plane: &control_plane,
                        shape,
                    };
                    self.build_platform(&session, &layout, &build, &spec).await
                };
                self.finish(
                    &session,
                    &layout,
                    &data_plane_id,
                    &Account::Platform,
                    capacity,
                    outcome,
                )
                .await
            }
        }
    }

    async fn deprovision(&self, id: &DataPlaneId) -> Result<(), CoreError> {
        let resources = self.inventory.unreleased(id).await?;
        let nothing_recorded = resources.is_empty();
        match self.release(id, resources).await {
            Err(error) if nothing_recorded && is_out_of_reach(&error) => {
                warn!(data_plane_id = %id, %error, "nothing is recorded for this data plane and its account cannot be searched, it counts as released");
                Ok(())
            }
            outcome => outcome,
        }
    }

    async fn resize(&self, id: &DataPlaneId, profile: &ClusterProfile) -> Result<(), CoreError> {
        let resources = self.inventory.unreleased(id).await?;
        let find = |kind: ResourceKind| {
            resources
                .iter()
                .find(|resource| resource.kind == kind)
                .map(|resource| resource.provider_id.as_str())
        };
        let (Some(cluster_id), Some(pool_id)) =
            (find(ResourceKind::Cluster), find(ResourceKind::NodePool))
        else {
            return Err(CoreError::InternalError(format!(
                "data plane {id} has no recorded cluster to resize"
            )));
        };

        let (account, region) = self.locate(id).await?;
        let Account::Customer(credential_id) = account else {
            return Err(CoreError::InternalError(format!(
                "data plane {id} was built in the platform account: only a customer cluster can be resized"
            )));
        };
        let session = self.open(&credential_id).await?;
        let layout = Layout::new(&self.config, region.as_str());

        let pool: Pool = session
            .get(&layout.pool(pool_id), &[])
            .await
            .map_err(|error| failure("read the node pool", error))?;
        if pool.node_type != profile.node_type().as_str() {
            return Err(CoreError::InternalError(format!(
                "scaleway cannot change the node type of an existing pool from {} to {}",
                pool.node_type,
                profile.node_type().as_str()
            )));
        }

        let cluster: Cluster = session
            .get(&layout.cluster(cluster_id), &[])
            .await
            .map_err(|error| failure("read the cluster", error))?;
        let target_type = profile.control_plane().id.as_str();
        let change_type = cluster.kind != target_type;
        if change_type {
            let available: ClusterTypeList = session
                .get(
                    &format!("{}/available-types", layout.cluster(cluster_id)),
                    &[],
                )
                .await
                .map_err(|error| failure("list the reachable control planes", error))?;
            if !available
                .cluster_types
                .iter()
                .any(|available| available.name == target_type)
            {
                return Err(provider(format!(
                    "scaleway cannot move this cluster from control plane {} to {target_type}",
                    cluster.kind
                )));
            }
        }

        let autoscaling = profile.mode().limits().autoscaling;
        let min = u32::from(profile.min_nodes());
        let max = u32::from(profile.max_nodes());
        let mut body = json!({
            "autoscaling": autoscaling,
            "size": if autoscaling { pool.size.max(min).min(max) } else { min },
        });
        if autoscaling {
            body["min_size"] = json!(min);
            body["max_size"] = json!(max);
        }
        let _: Pool = session
            .patch(&layout.pool(pool_id), &body)
            .await
            .map_err(|error| failure("resize the node pool", error))?;

        if change_type {
            let _: Cluster = session
                .post(
                    &format!("{}/set-type", layout.cluster(cluster_id)),
                    &json!({ "type": target_type }),
                )
                .await
                .map_err(|error| failure("change the control plane", error))?;
        }
        Ok(())
    }

    async fn reshape(&self, id: &DataPlaneId, shape: &ClusterShape) -> Result<Capacity, CoreError> {
        let (account, region) = self.locate(id).await?;
        if !matches!(account, Account::Platform) {
            return Err(CoreError::InternalError(format!(
                "data plane {id} was not built in the platform account: only a platform cluster is reshaped"
            )));
        }

        let resources = self.inventory.unreleased(id).await?;
        let Some(cluster) = resources
            .iter()
            .find(|resource| resource.kind == ResourceKind::Cluster)
        else {
            return Err(CoreError::InternalError(format!(
                "data plane {id} has no recorded cluster to reshape"
            )));
        };

        let session = Session::platform(&self.http, &self.platform()?.account)?;
        let layout = Layout::new(&self.config, region.as_str());
        let servers = session
            .server_types(&layout.server_types())
            .await
            .map_err(|error| interrupted("read node types", error))?;
        let capacity = capacity_of(
            &servers,
            &shape.node_type,
            shape.max_nodes,
            shape.volume_gib,
        )?;

        let LivePools {
            resource,
            pool,
            others: mut leftovers,
        } = self
            .live_pool(
                &session,
                &layout,
                id,
                &cluster.provider_id,
                &resources,
                shape,
            )
            .await?;
        if pool.node_type == shape.node_type {
            self.patch_platform_pool(&session, &layout, &cluster.provider_id, &pool, shape)
                .await?;
        } else {
            let security_group = resources
                .iter()
                .find(|resource| resource.kind == ResourceKind::SecurityGroup)
                .map(|resource| resource.provider_id.as_str());
            let home = PoolHome {
                cluster_id: &cluster.provider_id,
                security_group,
            };
            self.replace_platform_pool(&session, &layout, id, &home, shape)
                .await?;
            leftovers.push(resource);
        }
        self.teardown(&session, &layout, id, leftovers)
            .await
            .map_err(|error| unfinished("remove the old node pool", &error))?;
        Ok(capacity)
    }
}

fn capacity_of(
    servers: &HashMap<String, ServerType>,
    node_type: &str,
    nodes: u32,
    storage_gib: u32,
) -> Result<Capacity, CoreError> {
    let node = servers
        .get(node_type)
        .ok_or_else(|| ProfileError::NodeTypeUnavailable {
            node_type: node_type.to_string(),
        })?;
    let cpu_millis = node.ncpus.saturating_mul(1000).saturating_mul(nodes);
    let memory_mib = u32::try_from(node.ram / MIB)
        .unwrap_or(u32::MAX)
        .saturating_mul(nodes);
    Capacity::new(cpu_millis, memory_mib, storage_gib.max(1))
}

/// A step of a reshape that has to be tried again: the cluster is, or may be,
/// between two shapes.
fn unfinished(step: &str, error: &CoreError) -> CoreError {
    warn!(%error, step, "a reshape stopped before its end");
    let reason = match error {
        CoreError::Provision(error) => error.to_string(),
        _ => format!("scaleway could not {step}"),
    };
    ProvisionError::ReshapeUnfinished { reason }.into()
}

/// A provider that does not answer has not refused the shape.
fn interrupted(step: &str, error: ApiError) -> CoreError {
    if error.is_transient() {
        unfinished(step, &failure(step, error))
    } else {
        failure(step, error)
    }
}

fn failure(step: &str, error: ApiError) -> CoreError {
    if error.has_kind("quotas_exceeded") {
        ProvisionError::QuotaExceeded.into()
    } else if error.has_kind("out_of_stock") || error.mentions_location() {
        ProvisionError::RegionUnavailable.into()
    } else if error.is_denied() {
        ProvisionError::CredentialRejected.into()
    } else {
        match error {
            ApiError::Status {
                status, message, ..
            } => ProvisionError::Provider(format!(
                "scaleway could not {step}: it answered {status}: {message}"
            ))
            .into(),
            other => CoreError::InternalError(format!("scaleway could not {step}: {other}")),
        }
    }
}

/// Whether an account cannot be reached for good: trying again later gives the
/// same answer.
fn is_out_of_reach(error: &CoreError) -> bool {
    matches!(
        error,
        CoreError::DataPlaneNotFound { .. }
            | CoreError::ProvisioningUnavailable { .. }
            | CoreError::Provision(
                ProvisionError::CredentialRejected | ProvisionError::RegionUnavailable
            )
            | CoreError::Credential(
                CredentialError::Invalid
                    | CredentialError::NotFound { .. }
                    | CredentialError::NotEnabled
            )
    )
}

fn provider(reason: String) -> CoreError {
    ProvisionError::Provider(reason).into()
}

fn numeric_key(name: &str) -> Vec<u64> {
    name.split('.')
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}
