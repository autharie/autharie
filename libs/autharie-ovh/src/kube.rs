use crate::client::{OvhClient, OvhError};
use autharie_domain::{
    CoreError,
    dataplane::{
        blueprint::ClusterBlueprint,
        bootstrap::{BootstrapRequest, BootstrapTarget, ClusterBootstrapper},
        cloud_provider::Provider,
        cluster_profile::ClusterProfile,
        credential::SecretString,
        herald_identity::HeraldBinding,
        inventory::{ClusterInventory, ProvisionedResource, ResourceKind},
        provisioner::{
            ClusterProvisioner, ProvisionError, ProvisionRequest, ProvisionTarget,
            ProvisionedCluster,
        },
        shape::ClusterShape,
        value_objects::{Capacity, DataPlaneId, DeploymentResources, Region},
    },
    organisation::OrganisationId,
};
use network::Attachment;
use serde::Deserialize;
use serde_json::json;
use std::{net::IpAddr, time::Duration};
use tokio::time::sleep;
use tracing::{info, warn};

mod network;

#[cfg(test)]
mod fakes;
#[cfg(test)]
mod tests;

const STATUS_READY: &str = "READY";
const STATUS_QUOTA: &str = "USER_QUOTA_ERROR";
const STATUS_OUT_OF_STOCK: &str = "FLAVOR_OUT_OF_STOCK_ERROR";
const FLAVOR_AVAILABLE: &str = "available";
const POOL_NAME: &str = "default";
const UPDATE_POLICY: &str = "MINIMAL_DOWNTIME";
const DEV_NODES: u32 = 1;
const MILLIS_PER_VCPU: u32 = 1000;
const MIB_PER_GB: u32 = 1024;
/// OVH answers a cluster creation only once it has reserved it, which took
/// longer than the client's usual 10 seconds in production.
const CREATE_TIMEOUT: Duration = Duration::from_secs(120);
/// How many times a creation whose answer was lost looks for the cluster it
/// may have made anyway.
const ADOPT_ATTEMPTS: u32 = 4;

#[derive(Clone)]
pub struct OvhKubeConfig {
    pub endpoint: String,
    pub application_key: String,
    pub application_secret: SecretString,
    pub consumer_key: SecretString,
    pub project_id: String,
    pub dev_flavor: String,
    pub starter_flavor: String,
    pub starter_nodes: u32,
    pub gateway_model: String,
    pub kube_version: String,
    pub plan: String,
    pub poll_interval: Duration,
    pub poll_attempts: u32,
}

pub struct OvhKubeProvisioner<I, B> {
    client: OvhClient,
    config: OvhKubeConfig,
    inventory: I,
    bootstrapper: B,
}

#[derive(Deserialize)]
struct Flavor {
    name: String,
    #[serde(rename = "vCPUs")]
    vcpus: u32,
    ram: u32,
    state: String,
}

#[derive(Deserialize)]
struct Cluster {
    id: String,
    #[serde(default)]
    name: String,
    status: String,
    #[serde(rename = "nodesUrl", default)]
    nodes_url: Option<String>,
    #[serde(default)]
    region: String,
}

#[derive(Deserialize)]
struct NodePool {
    status: String,
    #[serde(rename = "availableNodes", default)]
    available_nodes: u32,
}

#[derive(Deserialize)]
struct Node {
    status: String,
}

#[derive(Deserialize)]
struct Kubeconfig {
    content: String,
}

struct Build<'a> {
    id: &'a DataPlaneId,
    owner: Option<OrganisationId>,
    region: &'a Region,
    blueprint: ClusterBlueprint,
}

impl Build<'_> {
    fn is_starter(&self) -> bool {
        self.blueprint == ClusterBlueprint::Starter
    }
}

struct Built {
    herald: HeraldBinding,
    gateway_address: Option<String>,
    egress_address: Option<IpAddr>,
}

enum PollError {
    Transient,
    Fatal(CoreError),
}

impl PollError {
    fn read(step: &str, error: OvhError) -> Self {
        if error.is_transient() {
            Self::Transient
        } else {
            Self::Fatal(failure(step, error))
        }
    }
}

impl<I: ClusterInventory, B: ClusterBootstrapper> OvhKubeProvisioner<I, B> {
    pub fn new(config: OvhKubeConfig, inventory: I, bootstrapper: B) -> Result<Self, OvhError> {
        let client = OvhClient::new(
            &config.endpoint,
            &config.application_key,
            config.application_secret.clone(),
            config.consumer_key.clone(),
        )?;

        Ok(Self {
            client,
            config,
            inventory,
            bootstrapper,
        })
    }

    fn kube_path(&self, tail: &str) -> String {
        format!("cloud/project/{}/kube{tail}", self.config.project_id)
    }

    fn flavor(&self, blueprint: ClusterBlueprint) -> &str {
        match blueprint {
            ClusterBlueprint::Starter => &self.config.starter_flavor,
            _ => &self.config.dev_flavor,
        }
    }

    fn nodes(&self, blueprint: ClusterBlueprint) -> u32 {
        match blueprint {
            ClusterBlueprint::Starter => self.config.starter_nodes,
            _ => DEV_NODES,
        }
    }

    async fn capacity(
        &self,
        build: &Build<'_>,
        shape: &ClusterShape,
        minimum: &DeploymentResources,
    ) -> Result<Capacity, CoreError> {
        let region = build.region;
        let wanted = self.flavor(build.blueprint);
        let nodes = self.nodes(build.blueprint);
        let path = format!(
            "cloud/project/{}/capabilities/kube/flavors?region={}",
            self.config.project_id,
            region.as_str()
        );
        let flavors: Vec<Flavor> = self
            .client
            .get(&path)
            .await
            .map_err(|error| failure("list the flavors", error))?;
        let flavor = flavors
            .iter()
            .find(|flavor| flavor.name == wanted && flavor.state == FLAVOR_AVAILABLE)
            .ok_or(ProvisionError::RegionUnavailable)?;

        Capacity::new(
            flavor
                .vcpus
                .saturating_mul(MILLIS_PER_VCPU)
                .saturating_mul(nodes),
            flavor.ram.saturating_mul(MIB_PER_GB).saturating_mul(nodes),
            shape.volume_gib.max(minimum.storage_gib).max(1),
        )
    }

    /// Creates the cluster, or takes over the one an earlier attempt made:
    /// the name is the data plane's, so a cluster found under it is ours. A
    /// creation that failed without an answer from OVH may still have gone
    /// through, so it is looked for before the failure is believed.
    async fn create(
        &self,
        build: &Build<'_>,
        attachment: Option<&Attachment>,
    ) -> Result<Cluster, CoreError> {
        let name = format!("autharie-{}", build.id);
        if let Some(cluster) = self
            .find_named(&name)
            .await
            .map_err(|error| failure("list the clusters", error))?
        {
            info!(data_plane_id = %build.id, provider_id = %cluster.id, "taking over a cluster an earlier attempt created");
            self.record_created(build.id, &cluster.id).await?;
            return Ok(cluster);
        }

        let nodes = self.nodes(build.blueprint);
        let mut body = json!({
            "name": name,
            "region": build.region.as_str(),
            "version": self.config.kube_version,
            "plan": self.config.plan,
            "updatePolicy": UPDATE_POLICY,
            "nodepool": {
                "name": POOL_NAME,
                "flavorName": self.flavor(build.blueprint),
                "desiredNodes": nodes,
                "minNodes": nodes,
                "maxNodes": nodes,
                "autoscale": false,
                "monthlyBilled": false,
                "antiAffinity": false,
            },
        });
        if let Some(attachment) = attachment {
            body["privateNetworkId"] = json!(attachment.network_id);
            body["nodesSubnetId"] = json!(attachment.subnet_id);
            body["loadBalancersSubnetId"] = json!(attachment.subnet_id);
            body["privateNetworkConfiguration"] = json!({
                "privateNetworkRoutingAsDefault": true,
                "defaultVrackGateway": attachment.gateway_ip,
            });
        }
        let cluster = match self
            .client
            .post_within::<Cluster>(&self.kube_path(""), Some(&body), CREATE_TIMEOUT)
            .await
        {
            Ok(cluster) => cluster,
            Err(error) if error.is_transient() => match self.adopt(&name).await {
                Some(cluster) => {
                    warn!(data_plane_id = %build.id, provider_id = %cluster.id, %error, "the creation went unanswered but the cluster exists");
                    cluster
                }
                None => return Err(failure("create the cluster", error)),
            },
            Err(error) => return Err(failure("create the cluster", error)),
        };

        self.record_created(build.id, &cluster.id).await?;
        Ok(cluster)
    }

    async fn find_named(&self, name: &str) -> Result<Option<Cluster>, OvhError> {
        let ids: Vec<String> = self.client.get(&self.kube_path("")).await?;
        for id in ids {
            let cluster: Cluster = match self.client.get(&self.kube_path(&format!("/{id}"))).await {
                Ok(cluster) => cluster,
                Err(error) if error.is_not_found() => continue,
                Err(error) => return Err(error),
            };
            if cluster.name == name {
                return Ok(Some(cluster));
            }
        }
        Ok(None)
    }

    async fn adopt(&self, name: &str) -> Option<Cluster> {
        for attempt in 0..ADOPT_ATTEMPTS {
            if attempt > 0 {
                sleep(self.config.poll_interval).await;
            }
            match self.find_named(name).await {
                Ok(Some(cluster)) => return Some(cluster),
                Ok(None) => {}
                Err(error) => {
                    warn!(%error, "looking for a cluster whose creation went unanswered failed")
                }
            }
        }
        None
    }

    async fn record_created(&self, id: &DataPlaneId, cluster_id: &str) -> Result<(), CoreError> {
        let resource = ProvisionedResource {
            kind: ResourceKind::Cluster,
            provider_id: cluster_id.to_string(),
        };
        let Err(error) = self.inventory.record(id, &resource).await else {
            return Ok(());
        };

        if let Err(cleanup) = self
            .client
            .delete(&self.kube_path(&format!("/{cluster_id}")))
            .await
        {
            warn!(
                provider_id = %cluster_id,
                error = %cleanup,
                "a cluster created but not recorded could not be deleted"
            );
        }
        Err(error)
    }

    async fn observe(&self, cluster_id: &str, nodes: u32) -> Result<Option<Cluster>, PollError> {
        let cluster_path = self.kube_path(&format!("/{cluster_id}"));
        let cluster: Cluster = self
            .client
            .get(&cluster_path)
            .await
            .map_err(|error| PollError::read("read the cluster", error))?;
        check_status(&cluster.status, "cluster")?;

        let pools: Vec<NodePool> = self
            .client
            .get(&format!("{cluster_path}/nodepool"))
            .await
            .map_err(|error| PollError::read("read the node pool", error))?;
        for pool in &pools {
            check_status(&pool.status, "node pool")?;
        }

        let pool_ready = pools.iter().any(|pool| pool.available_nodes >= nodes);
        if cluster.status == STATUS_READY && pool_ready {
            return Ok(Some(cluster));
        }

        let nodes: Vec<Node> = self
            .client
            .get(&format!("{cluster_path}/node"))
            .await
            .map_err(|error| PollError::read("read the nodes", error))?;
        for node in &nodes {
            check_status(&node.status, "node")?;
        }
        Ok(None)
    }

    async fn wait_ready(&self, cluster_id: &str, nodes: u32) -> Result<Cluster, CoreError> {
        for attempt in 0..self.config.poll_attempts {
            if attempt > 0 {
                sleep(self.config.poll_interval).await;
            }
            match self.observe(cluster_id, nodes).await {
                Ok(Some(cluster)) => return Ok(cluster),
                Ok(None) | Err(PollError::Transient) => {}
                Err(PollError::Fatal(error)) => return Err(error),
            }
        }
        Err(ProvisionError::NodePoolNeverConverged.into())
    }

    async fn build(&self, build: &Build<'_>) -> Result<Built, CoreError> {
        let attachment = if build.is_starter() {
            Some(self.attach(build).await?)
        } else {
            None
        };
        let cluster = self.create(build, attachment.as_ref()).await?;
        let cluster_id = cluster.id.as_str();
        let ready = self
            .wait_ready(cluster_id, self.nodes(build.blueprint))
            .await?;
        let kubeconfig: Kubeconfig = self
            .client
            .post(&self.kube_path(&format!("/{cluster_id}/kubeconfig")), None)
            .await
            .map_err(|error| failure("fetch the kubeconfig", error))?;
        let herald = self
            .bootstrapper
            .bootstrap(BootstrapRequest {
                data_plane_id: *build.id,
                owner: build.owner,
                region: build.region.clone(),
                kubeconfig: SecretString::new(kubeconfig.content),
                target: bootstrap_target(build.blueprint),
            })
            .await?;

        Ok(Built {
            herald,
            gateway_address: if build.is_starter() {
                None
            } else {
                ready.nodes_url
            },
            egress_address: attachment.map(|attachment| attachment.egress),
        })
    }

    async fn finish(
        &self,
        id: &DataPlaneId,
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
                self.rollback(id).await;
                Err(error)
            }
        }
    }

    async fn rollback(&self, id: &DataPlaneId) {
        let outcome = match self.inventory.unreleased(id).await {
            Ok(resources) => self.teardown(id, resources).await,
            Err(error) => Err(error),
        };
        if let Err(error) = outcome {
            warn!(data_plane_id = %id, %error, "rollback left resources behind");
        }
    }

    /// Deletes in the reverse order of the build: the cluster (after the load
    /// balancers its Services made, when it sits on a network of its own),
    /// then the gateway, the subnet and the network.
    async fn teardown(
        &self,
        id: &DataPlaneId,
        mut resources: Vec<ProvisionedResource>,
    ) -> Result<(), CoreError> {
        resources.retain(|resource| teardown_rank(resource.kind).is_some());
        resources.sort_by_key(|resource| teardown_rank(resource.kind));
        let attached = resources
            .iter()
            .any(|resource| resource.kind == ResourceKind::PrivateNetwork);

        for resource in &resources {
            if resource.kind == ResourceKind::Cluster {
                if attached {
                    self.sweep_load_balancers(&resource.provider_id).await?;
                }
                let path = self.kube_path(&format!("/{}", resource.provider_id));
                match self.client.delete(&path).await {
                    Ok(()) => {}
                    Err(error) if error.is_not_found() => {}
                    Err(error) => return Err(failure("delete the cluster", error)),
                }
                self.wait_gone(&path).await?;
            } else {
                self.delete_network_resource(resource).await?;
            }
            self.inventory.mark_released(id, resource).await?;
            info!(data_plane_id = %id, kind = resource.kind.as_str(), "resource released");
        }
        Ok(())
    }

    async fn wait_gone(&self, path: &str) -> Result<(), CoreError> {
        for attempt in 0..self.config.poll_attempts {
            if attempt > 0 {
                sleep(self.config.poll_interval).await;
            }
            match self.client.get::<serde_json::Value>(path).await {
                Ok(_) => {}
                Err(error) if error.is_not_found() => return Ok(()),
                Err(error) if error.is_transient() => {}
                Err(error) => return Err(failure("wait for a deletion", error)),
            }
        }
        Err(CoreError::InternalError(format!(
            "ovh did not finish deleting {path} in time"
        )))
    }
}

fn teardown_rank(kind: ResourceKind) -> Option<u8> {
    match kind {
        ResourceKind::Cluster => Some(0),
        ResourceKind::PublicGateway => Some(1),
        ResourceKind::Subnet => Some(2),
        ResourceKind::PrivateNetwork => Some(3),
        ResourceKind::NodePool
        | ResourceKind::GatewayIp
        | ResourceKind::GatewayNetwork
        | ResourceKind::SecurityGroup => None,
    }
}

fn platform_build(
    target: &ProvisionTarget,
) -> Result<(ClusterBlueprint, &ClusterShape), CoreError> {
    match target {
        ProvisionTarget::Platform {
            provider: Provider::Ovh,
            blueprint: blueprint @ (ClusterBlueprint::Dev | ClusterBlueprint::Starter),
            shape,
        } => Ok((*blueprint, shape)),
        _ => Err(unavailable(
            "ovh builds only the Dev and Starter blueprints in the platform account",
        )),
    }
}

fn bootstrap_target(blueprint: ClusterBlueprint) -> BootstrapTarget {
    BootstrapTarget::Platform {
        provider: Provider::Ovh,
        blueprint,
    }
}

fn unavailable(reason: &str) -> CoreError {
    CoreError::ProvisioningUnavailable {
        reason: reason.to_string(),
    }
}

fn check_status(status: &str, what: &str) -> Result<(), PollError> {
    let fatal = match status {
        STATUS_QUOTA => CoreError::from(ProvisionError::QuotaExceeded),
        STATUS_OUT_OF_STOCK => ProvisionError::RegionUnavailable.into(),
        "ERROR" | "USER_ERROR" => {
            CoreError::InternalError(format!("ovh reported the {what} as {status}"))
        }
        _ => return Ok(()),
    };
    Err(PollError::Fatal(fatal))
}

fn failure(step: &str, error: OvhError) -> CoreError {
    let OvhError::Status { status, body } = &error else {
        return CoreError::InternalError(format!("ovh could not {step}: {error}"));
    };
    let lowered = body.to_ascii_lowercase();

    if lowered.contains("quota") {
        ProvisionError::QuotaExceeded.into()
    } else if matches!(status.as_u16(), 401 | 403) {
        ProvisionError::CredentialRejected.into()
    } else if matches!(status.as_u16(), 400 | 404) && lowered.contains("region") {
        ProvisionError::RegionUnavailable.into()
    } else {
        CoreError::InternalError(format!("ovh could not {step}: {error}"))
    }
}

impl<I: ClusterInventory, B: ClusterBootstrapper> ClusterProvisioner for OvhKubeProvisioner<I, B> {
    async fn provision(&self, request: ProvisionRequest) -> Result<ProvisionedCluster, CoreError> {
        let (blueprint, shape) = platform_build(&request.target)?;
        self.bootstrapper.check(bootstrap_target(blueprint))?;
        let build = Build {
            id: &request.data_plane_id,
            owner: request.owner,
            region: &request.region,
            blueprint,
        };
        let capacity = self.capacity(&build, shape, &request.minimum).await?;
        let outcome = self.build(&build).await;

        self.finish(&request.data_plane_id, capacity, outcome).await
    }

    async fn deprovision(&self, id: &DataPlaneId) -> Result<(), CoreError> {
        let resources = self.inventory.unreleased(id).await?;
        self.teardown(id, resources).await
    }

    async fn resize(&self, _id: &DataPlaneId, _profile: &ClusterProfile) -> Result<(), CoreError> {
        Err(unavailable(
            "a cluster on ovh has a fixed node pool and cannot be resized",
        ))
    }

    async fn reshape(
        &self,
        _id: &DataPlaneId,
        _shape: &ClusterShape,
    ) -> Result<Capacity, CoreError> {
        Err(unavailable(
            "a cluster on ovh has a fixed node pool and cannot be reshaped",
        ))
    }
}
