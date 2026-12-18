use super::{Build, OvhKubeProvisioner, failure};
use crate::client::OvhError;
use autharie_domain::{
    CoreError,
    dataplane::{
        bootstrap::ClusterBootstrapper,
        inventory::{ClusterInventory, ProvisionedResource, ResourceKind},
        provisioner::ProvisionError,
        value_objects::DataPlaneId,
    },
};
use serde::Deserialize;
use serde_json::json;
use std::{collections::BTreeSet, net::IpAddr};
use tokio::time::sleep;
use tracing::{info, warn};

const MAX_VLAN: u32 = 4094;
const VLAN_ATTEMPTS: usize = 8;
const SUBNET_CIDR: &str = "10.10.0.0/24";
const SUBNET_START: &str = "10.10.0.10";
const SUBNET_END: &str = "10.10.0.250";
const ACTIVE_NETWORK: &str = "ACTIVE";
const FAILED_NETWORK: &str = "ERROR";
const ACTIVE_GATEWAY: &str = "active";
const FAILED_GATEWAY: &str = "error";

/// What a Starter cluster is attached to: the private network in its region,
/// the subnet its nodes and load balancers use, and the gateway every node
/// routes its egress through.
pub(super) struct Attachment {
    pub network_id: String,
    pub subnet_id: String,
    pub gateway_ip: String,
    pub egress: IpAddr,
}

#[derive(Deserialize)]
struct Network {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(rename = "vlanId", default)]
    vlan_id: u32,
    #[serde(default)]
    status: String,
    #[serde(default)]
    regions: Vec<NetworkRegion>,
}

#[derive(Deserialize)]
struct NetworkRegion {
    region: String,
    #[serde(rename = "openstackId", default)]
    openstack_id: Option<String>,
    #[serde(default)]
    status: String,
}

#[derive(Deserialize)]
struct Subnet {
    id: String,
    #[serde(rename = "gatewayIp", default)]
    gateway_ip: Option<String>,
}

#[derive(Deserialize)]
struct Gateway {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    status: String,
    #[serde(rename = "externalInformation", default)]
    external: Option<External>,
}

#[derive(Deserialize)]
struct External {
    #[serde(default)]
    ips: Vec<ExternalIp>,
}

#[derive(Deserialize)]
struct ExternalIp {
    ip: String,
}

#[derive(Deserialize)]
struct LoadBalancer {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(rename = "floatingIp", default)]
    floating_ip: Option<FloatingIp>,
}

#[derive(Deserialize)]
struct FloatingIp {
    id: String,
}

impl<I: ClusterInventory, B: ClusterBootstrapper> OvhKubeProvisioner<I, B> {
    fn project_path(&self, tail: &str) -> String {
        format!("cloud/project/{}/{tail}", self.config.project_id)
    }

    pub(super) async fn attach(&self, build: &Build<'_>) -> Result<Attachment, CoreError> {
        self.require_vrack().await?;
        let network = self.private_network(build).await?;
        let network_id = self.wait_network(&network, build.region.as_str()).await?;
        let subnet = self.subnet(build, &network.id).await?;
        let gateway_ip = subnet.gateway_ip.clone().ok_or_else(|| {
            CoreError::InternalError("the ovh subnet has no gateway address".to_string())
        })?;
        let gateway = self.gateway(build, &network_id, &subnet.id).await?;
        let egress = egress_of(&gateway)?;

        Ok(Attachment {
            network_id,
            subnet_id: subnet.id,
            gateway_ip,
            egress,
        })
    }

    async fn require_vrack(&self) -> Result<(), CoreError> {
        match self
            .client
            .get::<serde_json::Value>(&self.project_path("vrack"))
            .await
        {
            Ok(_) => Ok(()),
            Err(error) if error.is_not_found() => Err(CoreError::InternalError(
                "the ovh project has no vRack".to_string(),
            )),
            Err(error) => Err(failure("read the project's vRack", error)),
        }
    }

    async fn private_network(&self, build: &Build<'_>) -> Result<Network, CoreError> {
        let name = format!("autharie-{}", build.id);
        let path = self.project_path("network/private");
        let networks: Vec<Network> = self
            .client
            .get(&path)
            .await
            .map_err(|error| failure("list the private networks", error))?;
        let taken: BTreeSet<u32> = networks.iter().map(|network| network.vlan_id).collect();
        if let Some(network) = networks.into_iter().find(|network| network.name == name) {
            info!(data_plane_id = %build.id, provider_id = %network.id, "taking over a private network an earlier attempt created");
            self.record_or_undo(
                build.id,
                ResourceKind::PrivateNetwork,
                &network.id,
                &format!("{path}/{}", network.id),
            )
            .await?;
            return Ok(network);
        }

        let mut free = (1..=MAX_VLAN).filter(|vlan| !taken.contains(vlan));

        for _ in 0..VLAN_ATTEMPTS {
            let vlan = free.next().ok_or(ProvisionError::QuotaExceeded)?;
            let body = json!({
                "name": name,
                "regions": [build.region.as_str()],
                "vlanId": vlan,
            });
            match self.client.post::<Network>(&path, Some(&body)).await {
                Ok(network) => {
                    self.record_or_undo(
                        build.id,
                        ResourceKind::PrivateNetwork,
                        &network.id,
                        &format!("{path}/{}", network.id),
                    )
                    .await?;
                    return Ok(network);
                }
                Err(error) if is_vlan_taken(&error) => {
                    warn!(data_plane_id = %build.id, vlan, "the vlan was taken meanwhile, trying the next one");
                }
                Err(error) => return Err(failure("create the private network", error)),
            }
        }
        Err(ProvisionError::QuotaExceeded.into())
    }

    async fn wait_network(&self, network: &Network, region: &str) -> Result<String, CoreError> {
        let path = self.project_path(&format!("network/private/{}", network.id));
        for attempt in 0..self.config.poll_attempts {
            if attempt > 0 {
                sleep(self.config.poll_interval).await;
            }
            let current: Network = match self.client.get(&path).await {
                Ok(current) => current,
                Err(error) if error.is_transient() => continue,
                Err(error) => return Err(failure("read the private network", error)),
            };
            if current.status == FAILED_NETWORK {
                return Err(CoreError::InternalError(
                    "ovh reported the private network as ERROR".to_string(),
                ));
            }
            let ready = current.regions.iter().find_map(|entry| {
                (entry.region == region && entry.status == ACTIVE_NETWORK)
                    .then(|| entry.openstack_id.clone())
                    .flatten()
            });
            if let Some(openstack_id) = ready {
                return Ok(openstack_id);
            }
        }
        Err(CoreError::InternalError(
            "the ovh private network never became active in its region".to_string(),
        ))
    }

    async fn subnet(&self, build: &Build<'_>, network: &str) -> Result<Subnet, CoreError> {
        let path = self.project_path(&format!("network/private/{network}/subnet"));
        let existing: Vec<Subnet> = self
            .client
            .get(&path)
            .await
            .map_err(|error| failure("list the subnets", error))?;
        let subnet = match existing.into_iter().next() {
            Some(subnet) => subnet,
            None => {
                let body = json!({
                    "region": build.region.as_str(),
                    "network": SUBNET_CIDR,
                    "start": SUBNET_START,
                    "end": SUBNET_END,
                    "dhcp": true,
                    "noGateway": false,
                });
                self.client
                    .post(&path, Some(&body))
                    .await
                    .map_err(|error| failure("create the subnet", error))?
            }
        };
        self.record_or_undo(
            build.id,
            ResourceKind::Subnet,
            &format!("{network}/{}", subnet.id),
            &format!("{path}/{}", subnet.id),
        )
        .await?;
        Ok(subnet)
    }

    async fn gateway(
        &self,
        build: &Build<'_>,
        network_id: &str,
        subnet_id: &str,
    ) -> Result<Gateway, CoreError> {
        let name = format!("autharie-{}", build.id);
        let region = build.region.as_str();
        if self.find_gateway(region, &name).await?.is_none() {
            let body = json!({ "name": name, "model": self.config.gateway_model });
            self.client
                .post::<serde_json::Value>(
                    &self.project_path(&format!(
                        "region/{region}/network/{network_id}/subnet/{subnet_id}/gateway"
                    )),
                    Some(&body),
                )
                .await
                .map_err(|error| failure("create the gateway", error))?;
        }

        let mut recorded = false;
        for attempt in 0..self.config.poll_attempts {
            if attempt > 0 {
                sleep(self.config.poll_interval).await;
            }
            let Some(gateway) = self.find_gateway(region, &name).await? else {
                continue;
            };
            if !recorded {
                self.record(
                    build.id,
                    ResourceKind::PublicGateway,
                    &format!("{region}/{}", gateway.id),
                )
                .await?;
                recorded = true;
            }
            match gateway.status.as_str() {
                ACTIVE_GATEWAY => return Ok(gateway),
                FAILED_GATEWAY => {
                    return Err(CoreError::InternalError(
                        "ovh reported the gateway as error".to_string(),
                    ));
                }
                _ => {}
            }
        }
        Err(CoreError::InternalError(
            "the ovh gateway never became active".to_string(),
        ))
    }

    async fn find_gateway(&self, region: &str, name: &str) -> Result<Option<Gateway>, CoreError> {
        let gateways: Vec<Gateway> = match self
            .client
            .get(&self.project_path(&format!("region/{region}/gateway")))
            .await
        {
            Ok(gateways) => gateways,
            Err(error) if error.is_transient() => return Ok(None),
            Err(error) => return Err(failure("list the gateways", error)),
        };
        Ok(gateways.into_iter().find(|gateway| gateway.name == name))
    }

    async fn record(
        &self,
        id: &DataPlaneId,
        kind: ResourceKind,
        provider_id: &str,
    ) -> Result<(), CoreError> {
        let resource = ProvisionedResource {
            kind,
            provider_id: provider_id.to_string(),
        };
        self.inventory.record(id, &resource).await
    }

    /// Records a resource, or deletes it when it cannot be recorded: nothing
    /// would ever find it again otherwise.
    async fn record_or_undo(
        &self,
        id: &DataPlaneId,
        kind: ResourceKind,
        provider_id: &str,
        path: &str,
    ) -> Result<(), CoreError> {
        let Err(error) = self.record(id, kind, provider_id).await else {
            return Ok(());
        };
        if let Err(cleanup) = self.client.delete(path).await {
            warn!(provider_id, kind = kind.as_str(), error = %cleanup, "a resource created but not recorded could not be deleted");
        }
        Err(error)
    }

    /// Deletes the load balancers the OVH cloud controller made for a
    /// cluster's `LoadBalancer` Services, with their floating IPs. They are
    /// not in the inventory: the adapter did not create them.
    pub(super) async fn sweep_load_balancers(&self, cluster_id: &str) -> Result<(), CoreError> {
        let cluster: super::Cluster = match self
            .client
            .get(&self.kube_path(&format!("/{cluster_id}")))
            .await
        {
            Ok(cluster) => cluster,
            Err(error) if error.is_not_found() => return Ok(()),
            Err(error) => return Err(failure("read the cluster", error)),
        };
        let region = cluster.region;
        let path = self.project_path(&format!("region/{region}/loadbalancing/loadbalancer"));
        let balancers: Vec<LoadBalancer> = self
            .client
            .get(&path)
            .await
            .map_err(|error| failure("list the load balancers", error))?;

        for balancer in balancers
            .into_iter()
            .filter(|balancer| balancer.name.contains(cluster_id))
        {
            let one = format!("{path}/{}", balancer.id);
            self.delete_if_present(&one, "delete a load balancer")
                .await?;
            self.wait_gone(&one).await?;
            if let Some(ip) = balancer.floating_ip {
                self.delete_if_present(
                    &self.project_path(&format!("region/{region}/floatingip/{}", ip.id)),
                    "delete a floating IP",
                )
                .await?;
            }
            info!(cluster_id, load_balancer = %balancer.id, "load balancer released");
        }
        Ok(())
    }

    pub(super) async fn delete_network_resource(
        &self,
        resource: &ProvisionedResource,
    ) -> Result<(), CoreError> {
        let id = resource.provider_id.as_str();
        match resource.kind {
            ResourceKind::PublicGateway => {
                let path = self.project_path(&format!("region/{}", split(id, "/gateway/")?));
                self.delete_if_present(&path, "delete the gateway").await?;
                self.wait_gone(&path).await
            }
            ResourceKind::Subnet => {
                let path =
                    self.project_path(&format!("network/private/{}", split(id, "/subnet/")?));
                self.delete_if_present(&path, "delete the subnet").await
            }
            ResourceKind::PrivateNetwork => {
                let path = self.project_path(&format!("network/private/{id}"));
                self.delete_if_present(&path, "delete the private network")
                    .await
            }
            other => Err(CoreError::InternalError(format!(
                "ovh does not know how to delete a {} resource",
                other.as_str()
            ))),
        }
    }

    async fn delete_if_present(&self, path: &str, step: &str) -> Result<(), CoreError> {
        match self.client.delete(path).await {
            Ok(()) => Ok(()),
            Err(error) if error.is_not_found() => Ok(()),
            Err(error) => Err(failure(step, error)),
        }
    }
}

/// `<parent>/<child>` as recorded, rejoined around the path segment that
/// names the child.
fn split(recorded: &str, segment: &str) -> Result<String, CoreError> {
    let (parent, child) = recorded.split_once('/').ok_or_else(|| {
        CoreError::InternalError(format!("an ovh resource id was recorded as {recorded}"))
    })?;
    Ok(format!("{parent}{segment}{child}"))
}

fn egress_of(gateway: &Gateway) -> Result<IpAddr, CoreError> {
    gateway
        .external
        .as_ref()
        .and_then(|external| external.ips.first())
        .and_then(|ip| ip.ip.parse().ok())
        .ok_or_else(|| {
            CoreError::InternalError("the ovh gateway has no public address".to_string())
        })
}

fn is_vlan_taken(error: &OvhError) -> bool {
    matches!(
        error,
        OvhError::Status { status, body }
            if matches!(status.as_u16(), 400 | 409) && body.to_ascii_lowercase().contains("vlan")
    )
}
