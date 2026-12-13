use crate::config::ScalewayConfig;

pub(crate) struct Layout {
    pub region: String,
    pub zone: String,
}

impl Layout {
    pub(crate) fn new(config: &ScalewayConfig, region: &str) -> Self {
        Self {
            region: region.to_string(),
            zone: format!("{region}-{}", config.zone_index),
        }
    }

    pub(crate) fn clusters(&self) -> String {
        format!("/k8s/v1/regions/{}/clusters", self.region)
    }

    pub(crate) fn cluster(&self, id: &str) -> String {
        format!("/k8s/v1/regions/{}/clusters/{id}", self.region)
    }

    pub(crate) fn pools(&self, cluster_id: &str) -> String {
        format!(
            "/k8s/v1/regions/{}/clusters/{cluster_id}/pools",
            self.region
        )
    }

    pub(crate) fn pool(&self, id: &str) -> String {
        format!("/k8s/v1/regions/{}/pools/{id}", self.region)
    }

    pub(crate) fn private_networks(&self) -> String {
        format!("/vpc/v2/regions/{}/private-networks", self.region)
    }

    pub(crate) fn private_network(&self, id: &str) -> String {
        format!("/vpc/v2/regions/{}/private-networks/{id}", self.region)
    }

    pub(crate) fn versions(&self) -> String {
        format!("/k8s/v1/regions/{}/versions", self.region)
    }

    pub(crate) fn cluster_types(&self) -> String {
        format!("/k8s/v1/regions/{}/cluster-types", self.region)
    }

    pub(crate) fn server_types(&self) -> String {
        format!("/instance/v1/zones/{}/products/servers", self.zone)
    }

    pub(crate) fn security_groups(&self) -> String {
        format!("/instance/v1/zones/{}/security_groups", self.zone)
    }

    pub(crate) fn security_group(&self, id: &str) -> String {
        format!("/instance/v1/zones/{}/security_groups/{id}", self.zone)
    }

    pub(crate) fn security_group_rules(&self, id: &str) -> String {
        format!(
            "/instance/v1/zones/{}/security_groups/{id}/rules",
            self.zone
        )
    }

    pub(crate) fn nodes_name(&self, cluster_id: &str) -> String {
        format!("{cluster_id}.nodes.k8s.{}.scw.cloud", self.region)
    }

    pub(crate) fn gateway_ips(&self) -> String {
        format!("/vpc-gw/v2/zones/{}/ips", self.zone)
    }

    pub(crate) fn gateway_ip(&self, id: &str) -> String {
        format!("/vpc-gw/v2/zones/{}/ips/{id}", self.zone)
    }

    pub(crate) fn gateways(&self) -> String {
        format!("/vpc-gw/v2/zones/{}/gateways", self.zone)
    }

    pub(crate) fn gateway(&self, id: &str) -> String {
        format!("/vpc-gw/v2/zones/{}/gateways/{id}", self.zone)
    }

    pub(crate) fn gateway_types(&self) -> String {
        format!("/vpc-gw/v2/zones/{}/gateway-types", self.zone)
    }

    pub(crate) fn gateway_networks(&self) -> String {
        format!("/vpc-gw/v2/zones/{}/gateway-networks", self.zone)
    }

    pub(crate) fn gateway_network(&self, id: &str) -> String {
        format!("/vpc-gw/v2/zones/{}/gateway-networks/{id}", self.zone)
    }
}
