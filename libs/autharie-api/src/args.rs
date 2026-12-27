use std::{fmt, path::PathBuf, time::Duration};

use clap::Parser;

use autharie_core::{
    AuthConfig, AutharieConfig, DataPlaneConfig, DatabaseConfig, HelmConfig, PlatformAccount,
    PlatformClusters, ScalewayConfig,
    clusters::WorkerSettings,
    dataplane::{
        credential::SecretString,
        shape::{ClusterShape, PlatformShapes, ShapeError, ShapeLimits},
    },
    version::Version,
};
use autharie_ovh::OvhKubeConfig;
use url::Url;

use crate::deployment_reachability::{ProbeSettings, ProbeVia, load_probe_ca};

/// `Args::default()` is the configuration clap produces from no arguments at
/// all: every group below carries the same defaults its `#[arg]` attributes
/// declare, so this is not a second set of values that can drift from them.
#[derive(Debug, Clone, Parser, Default)]
pub struct Args {
    #[command(flatten)]
    pub log: LogArgs,

    #[command(flatten)]
    pub db: DatabaseArgs,

    #[command(flatten)]
    pub auth: AuthArgs,

    #[command(flatten)]
    pub server: ServerArgs,

    #[command(flatten)]
    pub dataplane: DataPlaneArgs,

    #[command(flatten)]
    pub object_store: ObjectStoreArgs,

    #[command(flatten)]
    pub key_manager: KeyManagerArgs,

    #[command(flatten)]
    pub realm: RealmArgs,

    #[command(flatten)]
    pub ovh: OvhArgs,

    #[command(flatten)]
    pub certificate: CertificateArgs,

    #[command(flatten)]
    pub quickwit: QuickwitArgs,

    #[command(flatten)]
    pub customer_cloud: CustomerCloudArgs,

    #[command(flatten)]
    pub platform_clusters: PlatformClustersArgs,

    #[command(flatten)]
    pub platform_ovh: PlatformOvhArgs,

    #[command(flatten)]
    pub billing: BillingArgs,

    #[command(flatten)]
    pub support: SupportArgs,

    #[command(flatten)]
    pub discord_signals: DiscordSignalsArgs,

    #[command(flatten)]
    pub oncall: OncallArgs,

    #[command(flatten)]
    pub reachability: ReachabilityArgs,
}

impl Args {
    pub fn customer_cloud_blocker(&self) -> Option<&'static str> {
        if self.key_manager.config().is_none() {
            return Some("no key manager key is configured, so no credential can be opened");
        }
        if self.customer_cloud.control_plane_url.trim().is_empty() {
            return Some(
                "--customer-cloud-control-plane-url is empty, so no cluster could reach this control plane",
            );
        }
        if self.realm.admin().is_none() {
            return Some(
                "no realm administrator is configured, so no Herald identity can be minted",
            );
        }
        None
    }

    pub fn customer_cloud_active(&self) -> bool {
        self.customer_cloud.enabled && self.customer_cloud_blocker().is_none()
    }

    pub fn platform_clusters_blocker(&self) -> Option<&'static str> {
        if non_blank(self.platform_clusters.scaleway_secret_key.as_deref()).is_none() {
            return Some("no platform Scaleway secret key is configured");
        }
        if non_blank(self.platform_clusters.scaleway_project_id.as_deref()).is_none() {
            return Some("no platform Scaleway project id is configured");
        }
        if self.customer_cloud.control_plane_url.trim().is_empty() {
            return Some(
                "--customer-cloud-control-plane-url is empty, so no cluster could reach this control plane",
            );
        }
        if self.realm.admin().is_none() {
            return Some(
                "no realm administrator is configured, so no Herald identity can be minted",
            );
        }
        None
    }

    pub fn platform_clusters_active(&self) -> bool {
        self.platform_clusters.enabled && self.platform_clusters_blocker().is_none()
    }

    pub fn scaleway_config(&self) -> ScalewayConfig {
        ScalewayConfig {
            platform: if self.platform_clusters_active() {
                self.platform_clusters.clusters()
            } else {
                None
            },
            ..self.customer_cloud.scaleway_config()
        }
    }

    pub fn cluster_worker_active(&self) -> bool {
        self.customer_cloud_active() || self.platform_clusters_active()
    }

    /// `None` unless platform clusters are on and every OVHcloud setting is
    /// given: a Dev deployment placed on OVHcloud then fails its build with
    /// a reason rather than half-building.
    pub fn ovh_kube_config(&self) -> Option<OvhKubeConfig> {
        if !self.platform_clusters_active() || !self.platform_ovh.enabled {
            return None;
        }
        let ovh = &self.platform_ovh;
        Some(OvhKubeConfig {
            endpoint: non_blank(Some(&ovh.endpoint))?,
            application_key: non_blank(ovh.application_key.as_deref())?,
            application_secret: SecretString::new(non_blank(ovh.application_secret.as_deref())?),
            consumer_key: SecretString::new(non_blank(ovh.consumer_key.as_deref())?),
            project_id: non_blank(ovh.project_id.as_deref())?,
            dev_flavor: non_blank(Some(&ovh.dev_flavor))?,
            starter_flavor: non_blank(Some(&ovh.starter_flavor))?,
            starter_nodes: ovh.starter_nodes,
            gateway_model: non_blank(Some(&ovh.gateway_model))?,
            kube_version: non_blank(Some(&ovh.kube_version))?,
            plan: non_blank(Some(&ovh.plan))?,
            poll_interval: Duration::from_secs(self.customer_cloud.poll_interval_seconds),
            poll_attempts: self.customer_cloud.poll_attempts,
        })
    }
}

/// The platform's own OVHcloud project, where Dev and Starter clusters are
/// built when a deployment is placed in an OVHcloud location.
#[derive(Clone, clap::Args)]
pub struct PlatformOvhArgs {
    #[arg(
        id = "platform_ovh_enabled",
        long = "platform-ovh-enabled",
        env = "AUTHARIE_PLATFORM_OVH_ENABLED",
        long_help = "Whether Dev and Starter clusters may be built in the platform's OVHcloud project"
    )]
    pub enabled: bool,

    #[arg(
        id = "platform_ovh_endpoint",
        long = "platform-ovh-endpoint",
        env = "AUTHARIE_PLATFORM_OVH_ENDPOINT",
        default_value = "https://eu.api.ovh.com/1.0",
        long_help = "The OVHcloud API the project lives behind"
    )]
    pub endpoint: String,

    #[arg(
        id = "platform_ovh_application_key",
        long = "platform-ovh-application-key",
        env = "AUTHARIE_PLATFORM_OVH_APPLICATION_KEY",
        hide_env_values = true
    )]
    pub application_key: Option<String>,

    #[arg(
        id = "platform_ovh_application_secret",
        long = "platform-ovh-application-secret",
        env = "AUTHARIE_PLATFORM_OVH_APPLICATION_SECRET",
        hide_env_values = true
    )]
    pub application_secret: Option<String>,

    #[arg(
        id = "platform_ovh_consumer_key",
        long = "platform-ovh-consumer-key",
        env = "AUTHARIE_PLATFORM_OVH_CONSUMER_KEY",
        hide_env_values = true,
        long_help = "A consumer key holding GET, POST and DELETE on /cloud/project/<id>/kube*, and for Starter on /cloud/project/<id>/network/*, /cloud/project/<id>/region/* and GET on /cloud/project/<id>/vrack"
    )]
    pub consumer_key: Option<String>,

    #[arg(
        id = "platform_ovh_project_id",
        long = "platform-ovh-project-id",
        env = "AUTHARIE_PLATFORM_OVH_PROJECT_ID",
        long_help = "The Public Cloud project Dev clusters are built in"
    )]
    pub project_id: Option<String>,

    #[arg(
        id = "platform_ovh_dev_flavor",
        long = "platform-ovh-dev-flavor",
        env = "AUTHARIE_PLATFORM_OVH_DEV_FLAVOR",
        default_value = "d2-4"
    )]
    pub dev_flavor: String,

    #[arg(
        id = "platform_ovh_starter_flavor",
        long = "platform-ovh-starter-flavor",
        env = "AUTHARIE_PLATFORM_OVH_STARTER_FLAVOR",
        default_value = "d2-4"
    )]
    pub starter_flavor: String,

    #[arg(
        id = "platform_ovh_starter_nodes",
        long = "platform-ovh-starter-nodes",
        env = "AUTHARIE_PLATFORM_OVH_STARTER_NODES",
        default_value_t = 3,
        value_parser = clap::value_parser!(u32).range(1..),
    )]
    pub starter_nodes: u32,

    #[arg(
        id = "platform_ovh_gateway_model",
        long = "platform-ovh-gateway-model",
        env = "AUTHARIE_PLATFORM_OVH_GATEWAY_MODEL",
        default_value = "s",
        long_help = "The model of the OVH gateway a Starter cluster egresses through"
    )]
    pub gateway_model: String,

    #[arg(
        id = "platform_ovh_kube_version",
        long = "platform-ovh-kube-version",
        env = "AUTHARIE_PLATFORM_OVH_KUBE_VERSION",
        default_value = "1.36"
    )]
    pub kube_version: String,

    #[arg(
        id = "platform_ovh_plan",
        long = "platform-ovh-plan",
        env = "AUTHARIE_PLATFORM_OVH_PLAN",
        default_value = "free"
    )]
    pub plan: String,
}

impl Default for PlatformOvhArgs {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: "https://eu.api.ovh.com/1.0".to_string(),
            application_key: None,
            application_secret: None,
            consumer_key: None,
            project_id: None,
            dev_flavor: "d2-4".to_string(),
            starter_flavor: "d2-4".to_string(),
            starter_nodes: 3,
            gateway_model: "s".to_string(),
            kube_version: "1.36".to_string(),
            plan: "free".to_string(),
        }
    }
}

impl fmt::Debug for PlatformOvhArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformOvhArgs")
            .field("enabled", &self.enabled)
            .field("endpoint", &self.endpoint)
            .field("application_key", &format_args!("[redacted]"))
            .field("application_secret", &format_args!("[redacted]"))
            .field("consumer_key", &format_args!("[redacted]"))
            .field("project_id", &self.project_id)
            .field("dev_flavor", &self.dev_flavor)
            .field("starter_flavor", &self.starter_flavor)
            .field("starter_nodes", &self.starter_nodes)
            .field("gateway_model", &self.gateway_model)
            .field("kube_version", &self.kube_version)
            .field("plan", &self.plan)
            .finish()
    }
}

/// How the control plane administers the realm.
///
/// It does one administrative thing: create the client a data plane's Herald
/// authenticates as, when that data plane is registered. Nothing else here
/// touches the identity provider's administration, and the credentials below
/// should be scoped to managing clients rather than to everything -- on a
/// local stack they are the admin account, like everything else.
///
/// Left empty, no data plane gets an identity of its own and the installation
/// says so when one is registered.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct RealmArgs {
    /// The identity provider's base url, without the realm.
    #[arg(long, env = "REALM_ADMIN_URL", default_value = "")]
    pub admin_url: String,

    /// The realm data planes live in.
    #[arg(long, env = "REALM_NAME", default_value = "autharie")]
    pub name: String,

    /// The realm the administrator itself lives in, which is not the one being
    /// administered: FerrisKey's admin account is in `master`.
    #[arg(long, env = "REALM_ADMIN_REALM", default_value = "master")]
    pub admin_realm: String,

    #[arg(long, env = "REALM_ADMIN_CLIENT_ID", default_value = "admin-cli")]
    pub admin_client_id: String,

    #[arg(long, env = "REALM_ADMIN_USERNAME", default_value = "")]
    pub admin_username: String,

    #[arg(long, env = "REALM_ADMIN_PASSWORD", default_value = "")]
    pub admin_password: String,
}

impl RealmArgs {
    /// What this installation was given, if anything.
    pub fn admin(&self) -> Option<autharie_core::RealmAdmin> {
        autharie_core::RealmAdmin {
            base_url: self.admin_url.clone(),
            realm: self.name.clone(),
            admin_realm: self.admin_realm.clone(),
            admin_client_id: self.admin_client_id.clone(),
            admin_username: self.admin_username.clone(),
            admin_password: self.admin_password.clone(),
        }
        .configured()
    }
}

/// Creating clusters in a customer's own cloud account.
///
/// Off by default: with it off no catalog or verifier is composed, the worker
/// that builds clusters is not started, and creating a customer cloud
/// deployment is refused with a readable error. Turning it on also needs the
/// key manager (credentials are opened with it) and a realm administrator
/// (each cluster's Herald gets an identity of its own).
#[derive(clap::Args, Debug, Clone)]
pub struct CustomerCloudArgs {
    #[arg(
        long = "customer-cloud-enabled",
        env = "CUSTOMER_CLOUD_ENABLED",
        long_help = "Whether this installation builds clusters in customers' cloud accounts"
    )]
    pub enabled: bool,

    #[arg(
        long = "customer-cloud-scaleway-url",
        env = "CUSTOMER_CLOUD_SCALEWAY_URL",
        default_value = "https://api.scaleway.com",
        long_help = "Where the Scaleway API answers"
    )]
    pub scaleway_url: String,

    #[arg(
        long = "customer-cloud-worker-interval-seconds",
        env = "CUSTOMER_CLOUD_WORKER_INTERVAL_SECONDS",
        default_value_t = 15,
        long_help = "How often the worker looks for clusters to build and to release"
    )]
    pub worker_interval_seconds: u64,

    #[arg(
        long = "customer-cloud-claim-lease-seconds",
        env = "CUSTOMER_CLOUD_CLAIM_LEASE_SECONDS",
        default_value_t = 180,
        long_help = "How long a claim on a cluster lasts without renewal. The worker renews it every \
                     third of it while it builds or reshapes the cluster, so a worker that stops \
                     (a restart in the middle of a build) holds the plane for one lease at most. \
                     Values under 30 are raised to 30"
    )]
    pub claim_lease_seconds: u64,

    #[arg(
        long = "customer-cloud-control-plane-url",
        env = "CUSTOMER_CLOUD_CONTROL_PLANE_URL",
        default_value = "",
        long_help = "The public URL of this control plane, which each cluster's Herald calls"
    )]
    pub control_plane_url: String,

    #[arg(
        long = "customer-cloud-herald-issuer",
        env = "CUSTOMER_CLOUD_HERALD_ISSUER",
        long_help = "The issuer each cluster's Herald authenticates against. Defaults to --auth-issuer"
    )]
    pub herald_issuer: Option<String>,

    #[arg(
        long = "customer-cloud-chart",
        env = "CUSTOMER_CLOUD_CHART",
        default_value = "oci://ghcr.io/autharie/charts/autharie-dataplane",
        long_help = "The data plane chart installed in each new cluster"
    )]
    pub chart: String,

    #[arg(
        long = "customer-cloud-chart-version",
        env = "CUSTOMER_CLOUD_CHART_VERSION",
        long_help = "The chart version to install. Latest when unset"
    )]
    pub chart_version: Option<String>,

    #[arg(
        long = "customer-cloud-image-registry",
        env = "CUSTOMER_CLOUD_IMAGE_REGISTRY",
        long_help = "The registry the data plane images are pulled from. The chart's own default when unset"
    )]
    pub image_registry: Option<String>,

    #[arg(
        long = "customer-cloud-image-tag",
        env = "CUSTOMER_CLOUD_IMAGE_TAG",
        long_help = "The tag of the data plane images. The chart's appVersion when unset"
    )]
    pub image_tag: Option<String>,

    #[arg(
        long = "customer-cloud-helm-binary",
        env = "CUSTOMER_CLOUD_HELM_BINARY",
        default_value = "helm",
        long_help = "The helm executable used to bootstrap a cluster"
    )]
    pub helm_binary: PathBuf,

    #[arg(
        long = "customer-cloud-poll-interval-seconds",
        env = "CUSTOMER_CLOUD_POLL_INTERVAL_SECONDS",
        default_value_t = 15,
        long_help = "How often the provider is asked whether a cluster is ready"
    )]
    pub poll_interval_seconds: u64,

    #[arg(
        long = "customer-cloud-poll-attempts",
        env = "CUSTOMER_CLOUD_POLL_ATTEMPTS",
        default_value_t = 80,
        long_help = "How many times the provider is asked before the node pool is declared never converged"
    )]
    pub poll_attempts: u32,
}

impl Default for CustomerCloudArgs {
    fn default() -> Self {
        Self {
            enabled: false,
            scaleway_url: "https://api.scaleway.com".to_string(),
            worker_interval_seconds: 15,
            claim_lease_seconds: 180,
            control_plane_url: String::new(),
            herald_issuer: None,
            chart: "oci://ghcr.io/autharie/charts/autharie-dataplane".to_string(),
            chart_version: None,
            image_registry: None,
            image_tag: None,
            helm_binary: PathBuf::from("helm"),
            poll_interval_seconds: 15,
            poll_attempts: 80,
        }
    }
}

fn non_blank(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

impl CustomerCloudArgs {
    pub fn scaleway_config(&self) -> ScalewayConfig {
        ScalewayConfig {
            base_url: self.scaleway_url.clone(),
            poll_interval: Duration::from_secs(self.poll_interval_seconds),
            poll_attempts: self.poll_attempts,
            ..ScalewayConfig::default()
        }
    }

    pub fn helm_config(&self, auth: &AuthArgs) -> HelmConfig {
        HelmConfig {
            chart: self.chart.clone(),
            chart_version: non_blank(self.chart_version.as_deref()),
            image_registry: non_blank(self.image_registry.as_deref()),
            image_tag: non_blank(self.image_tag.as_deref()),
            helm_binary: self.helm_binary.clone(),
            ..HelmConfig::new(
                self.control_plane_url.trim(),
                non_blank(self.herald_issuer.as_deref()).unwrap_or_else(|| auth.issuer.clone()),
            )
        }
    }

    pub fn worker_interval(&self) -> Duration {
        Duration::from_secs(self.worker_interval_seconds.max(1))
    }

    pub fn worker_settings(&self) -> WorkerSettings {
        WorkerSettings {
            claim_lease: Duration::from_secs(self.claim_lease_seconds.max(30)),
            ..WorkerSettings::default()
        }
    }
}

#[derive(clap::Args, Clone)]
pub struct PlatformClustersArgs {
    #[arg(
        id = "platform_clusters_enabled",
        long = "platform-clusters-enabled",
        env = "AUTHARIE_PLATFORM_CLUSTERS_ENABLED",
        long_help = "Whether this installation builds clusters in its own Scaleway account for the Launch, Starter and Dev offers"
    )]
    pub enabled: bool,

    #[arg(
        long = "platform-scaleway-secret-key",
        env = "AUTHARIE_PLATFORM_SCALEWAY_SECRET_KEY",
        hide_env_values = true,
        long_help = "The secret key of the platform's own Scaleway account"
    )]
    pub scaleway_secret_key: Option<String>,

    #[arg(
        long = "platform-scaleway-project-id",
        env = "AUTHARIE_PLATFORM_SCALEWAY_PROJECT_ID",
        long_help = "The Scaleway project platform clusters are built in"
    )]
    pub scaleway_project_id: Option<String>,

    #[arg(
        long = "platform-gateway-type",
        env = "AUTHARIE_PLATFORM_GATEWAY_TYPE",
        long_help = "The Public Gateway type. The one with the smallest bandwidth when unset"
    )]
    pub gateway_type: Option<String>,

    #[arg(
        long = "platform-launch-node-type",
        env = "AUTHARIE_PLATFORM_LAUNCH_NODE_TYPE",
        default_value = "DEV1-M",
        long_help = "The node type of the shared Launch cluster"
    )]
    pub launch_node_type: String,

    #[arg(
        long = "platform-launch-min-nodes",
        env = "AUTHARIE_PLATFORM_LAUNCH_MIN_NODES",
        default_value_t = 1,
        long_help = "The fewest nodes of the shared Launch cluster"
    )]
    pub launch_min_nodes: u32,

    #[arg(
        long = "platform-launch-max-nodes",
        env = "AUTHARIE_PLATFORM_LAUNCH_MAX_NODES",
        default_value_t = 3,
        long_help = "The most nodes the shared Launch cluster scales to"
    )]
    pub launch_max_nodes: u32,

    #[arg(
        long = "platform-launch-volume-gib",
        env = "AUTHARIE_PLATFORM_LAUNCH_VOLUME_GIB",
        default_value_t = 100,
        long_help = "The volume budget, in GiB, of the shared Launch cluster"
    )]
    pub launch_volume_gib: u32,

    #[arg(
        long = "platform-starter-node-type",
        env = "AUTHARIE_PLATFORM_STARTER_NODE_TYPE",
        default_value = "DEV1-M",
        long_help = "The node type of a Starter cluster"
    )]
    pub starter_node_type: String,

    #[arg(
        long = "platform-starter-min-nodes",
        env = "AUTHARIE_PLATFORM_STARTER_MIN_NODES",
        default_value_t = 2,
        long_help = "The number of nodes of a Starter cluster"
    )]
    pub starter_min_nodes: u32,

    #[arg(
        long = "platform-starter-max-nodes",
        env = "AUTHARIE_PLATFORM_STARTER_MAX_NODES",
        default_value_t = 2,
        long_help = "The most nodes a Starter cluster may have, used to size its capacity"
    )]
    pub starter_max_nodes: u32,

    #[arg(
        long = "platform-starter-volume-gib",
        env = "AUTHARIE_PLATFORM_STARTER_VOLUME_GIB",
        default_value_t = 40,
        long_help = "The volume budget, in GiB, of a Starter cluster"
    )]
    pub starter_volume_gib: u32,

    #[arg(
        long = "platform-dev-node-type",
        env = "AUTHARIE_PLATFORM_DEV_NODE_TYPE",
        default_value = "DEV1-M",
        long_help = "The node type of a Dev cluster"
    )]
    pub dev_node_type: String,

    #[arg(
        long = "platform-dev-min-nodes",
        env = "AUTHARIE_PLATFORM_DEV_MIN_NODES",
        default_value_t = 1,
        long_help = "The number of nodes of a Dev cluster"
    )]
    pub dev_min_nodes: u32,

    #[arg(
        long = "platform-dev-max-nodes",
        env = "AUTHARIE_PLATFORM_DEV_MAX_NODES",
        default_value_t = 1,
        long_help = "The most nodes a Dev cluster may have, used to size its capacity"
    )]
    pub dev_max_nodes: u32,

    #[arg(
        long = "platform-dev-volume-gib",
        env = "AUTHARIE_PLATFORM_DEV_VOLUME_GIB",
        default_value_t = 20,
        long_help = "The volume budget, in GiB, of a Dev cluster"
    )]
    pub dev_volume_gib: u32,

    #[arg(
        long = "platform-node-types",
        env = "AUTHARIE_PLATFORM_NODE_TYPES",
        value_delimiter = ',',
        default_value = "DEV1-M,DEV1-L",
        long_help = "The node types a platform cluster may use, comma separated"
    )]
    pub node_types: Vec<String>,

    #[arg(
        long = "platform-limit-min-nodes",
        env = "AUTHARIE_PLATFORM_LIMIT_MIN_NODES",
        default_value_t = 1,
        long_help = "The fewest nodes any platform cluster may be given"
    )]
    pub limit_min_nodes: u32,

    #[arg(
        long = "platform-limit-max-nodes",
        env = "AUTHARIE_PLATFORM_LIMIT_MAX_NODES",
        default_value_t = 3,
        long_help = "The most nodes any one platform cluster may scale to"
    )]
    pub limit_max_nodes: u32,

    #[arg(
        long = "platform-limit-max-volume-gib",
        env = "AUTHARIE_PLATFORM_LIMIT_MAX_VOLUME_GIB",
        default_value_t = 100,
        long_help = "The largest volume budget, in GiB, of any platform cluster"
    )]
    pub limit_max_volume_gib: u32,

    #[arg(
        long = "platform-fleet-max-nodes",
        env = "AUTHARIE_PLATFORM_FLEET_MAX_NODES",
        default_value_t = 6,
        long_help = "The most nodes all platform clusters may reach together"
    )]
    pub fleet_max_nodes: u32,
}

impl Default for PlatformClustersArgs {
    fn default() -> Self {
        Self {
            enabled: false,
            scaleway_secret_key: None,
            scaleway_project_id: None,
            gateway_type: None,
            launch_node_type: "DEV1-M".to_string(),
            launch_min_nodes: 1,
            launch_max_nodes: 3,
            launch_volume_gib: 100,
            starter_node_type: "DEV1-M".to_string(),
            starter_min_nodes: 2,
            starter_max_nodes: 2,
            starter_volume_gib: 40,
            dev_node_type: "DEV1-M".to_string(),
            dev_min_nodes: 1,
            dev_max_nodes: 1,
            dev_volume_gib: 20,
            node_types: vec!["DEV1-M".to_string(), "DEV1-L".to_string()],
            limit_min_nodes: 1,
            limit_max_nodes: 3,
            limit_max_volume_gib: 100,
            fleet_max_nodes: 6,
        }
    }
}

impl fmt::Debug for PlatformClustersArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformClustersArgs")
            .field("enabled", &self.enabled)
            .field("scaleway_secret_key", &format_args!("[redacted]"))
            .field("scaleway_project_id", &self.scaleway_project_id)
            .field("gateway_type", &self.gateway_type)
            .field("launch_node_type", &self.launch_node_type)
            .field("launch_min_nodes", &self.launch_min_nodes)
            .field("launch_max_nodes", &self.launch_max_nodes)
            .field("launch_volume_gib", &self.launch_volume_gib)
            .field("starter_node_type", &self.starter_node_type)
            .field("starter_min_nodes", &self.starter_min_nodes)
            .field("starter_max_nodes", &self.starter_max_nodes)
            .field("starter_volume_gib", &self.starter_volume_gib)
            .field("dev_node_type", &self.dev_node_type)
            .field("dev_min_nodes", &self.dev_min_nodes)
            .field("dev_max_nodes", &self.dev_max_nodes)
            .field("dev_volume_gib", &self.dev_volume_gib)
            .field("node_types", &self.node_types)
            .field("limit_min_nodes", &self.limit_min_nodes)
            .field("limit_max_nodes", &self.limit_max_nodes)
            .field("limit_max_volume_gib", &self.limit_max_volume_gib)
            .field("fleet_max_nodes", &self.fleet_max_nodes)
            .finish()
    }
}

impl PlatformClustersArgs {
    pub fn clusters(&self) -> Option<PlatformClusters> {
        let secret_key = non_blank(self.scaleway_secret_key.as_deref())?;
        let project_id = non_blank(self.scaleway_project_id.as_deref())?;
        let mut clusters = PlatformClusters::new(PlatformAccount::new(secret_key, project_id));
        clusters.gateway_type = non_blank(self.gateway_type.as_deref());
        Some(clusters)
    }

    pub fn shapes(&self) -> Result<PlatformShapes, ShapeError> {
        PlatformShapes::new(
            ShapeLimits {
                node_types: self
                    .node_types
                    .iter()
                    .map(|node_type| node_type.trim().to_string())
                    .filter(|node_type| !node_type.is_empty())
                    .collect(),
                min_nodes: self.limit_min_nodes,
                max_nodes: self.limit_max_nodes,
                max_volume_gib: self.limit_max_volume_gib,
                fleet_max_nodes: self.fleet_max_nodes,
            },
            ClusterShape::new(
                self.launch_node_type.trim(),
                self.launch_min_nodes,
                self.launch_max_nodes,
                self.launch_volume_gib,
            )
            .map_err(|error| ShapeError::DefaultOutsideLimits {
                blueprint: "launch",
                reason: error.to_string(),
            })?,
            ClusterShape::new(
                self.starter_node_type.trim(),
                self.starter_min_nodes,
                self.starter_max_nodes,
                self.starter_volume_gib,
            )
            .map_err(|error| ShapeError::DefaultOutsideLimits {
                blueprint: "starter",
                reason: error.to_string(),
            })?,
            ClusterShape::new(
                self.dev_node_type.trim(),
                self.dev_min_nodes,
                self.dev_max_nodes,
                self.dev_volume_gib,
            )
            .map_err(|error| ShapeError::DefaultOutsideLimits {
                blueprint: "dev",
                reason: error.to_string(),
            })?,
        )
    }
}

#[derive(clap::Args, Clone)]
pub struct BillingArgs {
    #[arg(
        long = "billing-enabled",
        env = "BILLING_ENABLED",
        name = "BILLING_ENABLED",
        long_help = "Whether this installation invoices its customers"
    )]
    pub enabled: bool,

    #[arg(
        long = "billing-first-period",
        env = "BILLING_FIRST_PERIOD",
        name = "BILLING_FIRST_PERIOD",
        long_help = "The first month that is billed, as YYYY-MM. Nothing earlier is ever invoiced"
    )]
    pub first_period: Option<String>,

    #[arg(
        long = "billing-return-url",
        env = "BILLING_RETURN_URL",
        name = "BILLING_RETURN_URL",
        long_help = "Where a customer lands after adding a payment method"
    )]
    pub return_url: Option<String>,

    #[arg(
        long = "stripe-secret-key",
        env = "STRIPE_SECRET_KEY",
        hide_env_values = true,
        name = "STRIPE_SECRET_KEY",
        long_help = "The Stripe secret key this control plane calls the Stripe API with"
    )]
    pub stripe_secret_key: Option<String>,

    #[arg(
        long = "stripe-webhook-secret",
        env = "STRIPE_WEBHOOK_SECRET",
        hide_env_values = true,
        name = "STRIPE_WEBHOOK_SECRET",
        long_help = "The signing secret of the Stripe webhook endpoint, which proves an event is Stripe's"
    )]
    pub stripe_webhook_secret: Option<String>,

    #[arg(
        long = "stripe-api-base",
        env = "STRIPE_API_BASE",
        name = "STRIPE_API_BASE",
        default_value = "https://api.stripe.com",
        long_help = "Where the Stripe API answers"
    )]
    pub stripe_api_base: String,

    #[arg(
        long = "billing-vat-percent",
        env = "BILLING_VAT_PERCENT",
        name = "BILLING_VAT_PERCENT",
        default_value_t = 20,
        value_parser = clap::value_parser!(u32).range(0..=100),
        long_help = "The VAT rate, in percent, added to an offer whose price is entered excluding tax"
    )]
    pub vat_percent: u32,
}

impl Default for BillingArgs {
    fn default() -> Self {
        Self {
            enabled: false,
            first_period: None,
            return_url: None,
            stripe_secret_key: None,
            stripe_webhook_secret: None,
            stripe_api_base: "https://api.stripe.com".to_string(),
            vat_percent: 20,
        }
    }
}

impl fmt::Debug for BillingArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BillingArgs")
            .field("enabled", &self.enabled)
            .field("first_period", &self.first_period)
            .field("return_url", &self.return_url)
            .field("stripe_secret_key", &format_args!("[redacted]"))
            .field("stripe_webhook_secret", &format_args!("[redacted]"))
            .field("stripe_api_base", &self.stripe_api_base)
            .field("vat_percent", &self.vat_percent)
            .finish()
    }
}

#[derive(Clone, Default, clap::Args)]
pub struct SupportArgs {
    #[arg(
        long = "support-webhook-url",
        env = "SUPPORT_WEBHOOK_URL",
        name = "SUPPORT_WEBHOOK_URL",
        long_help = "Where support tickets and their messages are sent. Empty means no external system is connected: tickets are kept and nothing is sent"
    )]
    pub webhook_url: Option<String>,

    #[arg(
        long = "support-webhook-secret",
        env = "SUPPORT_WEBHOOK_SECRET",
        hide_env_values = true,
        name = "SUPPORT_WEBHOOK_SECRET",
        long_help = "The shared secret the support webhook requests are signed with. Required when the URL is set"
    )]
    pub webhook_secret: Option<String>,
}

impl fmt::Debug for SupportArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SupportArgs")
            .field("webhook_url", &self.webhook_url)
            .field("webhook_secret", &format_args!("[redacted]"))
            .finish()
    }
}

#[derive(Clone, Default, clap::Args)]
pub struct DiscordSignalsArgs {
    #[arg(
        long = "discord-signals-webhook-url",
        env = "DISCORD_SIGNALS_WEBHOOK_URL",
        hide_env_values = true,
        name = "DISCORD_SIGNALS_WEBHOOK_URL",
        long_help = "The Discord webhook every signal open and close is posted to. It carries a token. Empty means signals are kept and nothing is posted"
    )]
    pub webhook_url: Option<String>,

    #[arg(
        long = "discord-signals-username",
        env = "DISCORD_SIGNALS_USERNAME",
        name = "DISCORD_SIGNALS_USERNAME",
        default_value = "Autharie",
        long_help = "The name the messages are posted under, which tells the environments apart in a shared channel"
    )]
    pub username: String,

    #[arg(
        long = "discord-signals-role-id",
        env = "DISCORD_SIGNALS_ROLE_ID",
        name = "DISCORD_SIGNALS_ROLE_ID",
        long_help = "The id of the Discord role an outage mentions. Empty means @here, which skips members who are offline"
    )]
    pub role_id: Option<String>,
}

impl fmt::Debug for DiscordSignalsArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscordSignalsArgs")
            .field("webhook_url", &format_args!("[redacted]"))
            .field("username", &self.username)
            .field("role_id", &self.role_id)
            .finish()
    }
}

#[derive(Debug, Clone, Default, clap::Args)]
pub struct OncallArgs {
    #[arg(
        long = "oncall-link-url",
        env = "ONCALL_LINK_URL",
        name = "ONCALL_LINK_URL",
        long_help = "The console page an operator opens to link their Discord account, for example https://console.example/oncall/link. The one-time code is appended as the code query parameter. Empty means linking answers 503"
    )]
    pub link_url: Option<String>,
}

impl From<Args> for AutharieConfig {
    fn from(value: Args) -> Self {
        Self {
            database: value.db.into(),
            auth: value
                .auth
                .config_accepting(non_blank(value.customer_cloud.herald_issuer.as_deref())),
            dataplane: value.dataplane.into(),
            // Reads the same arguments the bucket provisioning does, so an
            // installation cannot end up creating one bucket and telling its
            // data planes to write into another.
            archive: value.object_store.archive_config(),
        }
    }
}

/// Where archives live.
///
/// Every field has a default that works against the RustFS in
/// `docker-compose.yaml`, so a fresh checkout archives somewhere without
/// anybody configuring anything. Pointing this at Scaleway is four
/// environment variables and no code.
#[derive(clap::Args, Debug, Clone)]
pub struct ObjectStoreArgs {
    #[arg(
        long = "object-store-endpoint",
        env = "OBJECT_STORE_ENDPOINT",
        name = "OBJECT_STORE_ENDPOINT",
        long_help = "Where the object store answers. Set for anything that is not AWS \
                     itself, which is every store this platform runs against today. \
                     Leaving it empty means AWS, not \"no object store\": that is what \
                     an empty bucket name is for."
    )]
    pub endpoint: Option<String>,

    #[arg(
        long = "object-store-region",
        env = "OBJECT_STORE_REGION",
        name = "OBJECT_STORE_REGION",
        default_value = "us-east-1",
        long_help = "Signed into every request. Self hosted stores mostly ignore which \
                     region it is and mind very much that there is one, so there is no \
                     default that quietly works in one place and not another."
    )]
    pub region: String,

    #[arg(
        long = "object-store-bucket",
        env = "OBJECT_STORE_BUCKET",
        name = "OBJECT_STORE_BUCKET",
        default_value = "autharie-backups",
        long_help = "The bucket archives are written under. One per installation, with \
                     tenants separated by prefix. Empty disables archiving entirely."
    )]
    pub bucket: String,

    #[arg(
        long = "object-store-access-key",
        env = "OBJECT_STORE_ACCESS_KEY",
        name = "OBJECT_STORE_ACCESS_KEY",
        default_value = "autharie",
        long_help = "Access key for the object store."
    )]
    pub access_key_id: String,

    #[arg(
        long = "object-store-secret-key",
        env = "OBJECT_STORE_SECRET_KEY",
        name = "OBJECT_STORE_SECRET_KEY",
        default_value = "autharieautharie",
        long_help = "Secret key for the object store."
    )]
    pub secret_access_key: String,

    #[arg(
        long = "object-store-path-style",
        env = "OBJECT_STORE_PATH_STYLE",
        name = "OBJECT_STORE_PATH_STYLE",
        default_value = "true",
        long_help = "Address buckets as host/bucket rather than bucket.host. True for \
                     every self hosted store; AWS wants it false. Getting it wrong \
                     produces a DNS failure naming the bucket, which reads like a \
                     permissions problem and is not one."
    )]
    pub force_path_style: bool,

    #[arg(
        long = "object-store-encryption",
        env = "OBJECT_STORE_ENCRYPTION",
        name = "OBJECT_STORE_ENCRYPTION",
        default_value = "managed",
        long_help = "What the store itself does to an object once it has it: managed, \
                     none, or kms:<key id>. The store decrypts on read whichever is \
                     chosen, so this protects the disks under the bucket and does not \
                     lock the provider out. An archive only the customer can read is a \
                     different mechanism and is not this setting."
    )]
    pub encryption: String,

    #[arg(
        long = "announcement-image-bucket",
        env = "ANNOUNCEMENT_IMAGE_BUCKET",
        name = "ANNOUNCEMENT_IMAGE_BUCKET",
        default_value = "autharie-announcements",
        long_help = "The bucket announcement header images are written to, in the same \
                     store and with the same credentials as the archives. Never the \
                     archive bucket itself. Empty switches images off: the image routes \
                     answer 503 and announcements work without one."
    )]
    pub announcement_image_bucket: String,
}

/// Where wrapping keys come from.
///
/// Defaults match the OpenBao in `docker-compose.yaml`, so a fresh checkout has
/// a working key manager without anybody configuring one.
#[derive(clap::Args, Debug, Clone)]
pub struct KeyManagerArgs {
    #[arg(
        long = "key-manager-address",
        env = "KEY_MANAGER_ADDRESS",
        name = "KEY_MANAGER_ADDRESS",
        default_value = "http://localhost:8200",
        long_help = "Where the key manager answers. Anything speaking the transit API: \
                     OpenBao, Vault, or a gateway in front of a cloud key manager."
    )]
    pub address: String,

    #[arg(
        long = "key-manager-token",
        env = "KEY_MANAGER_TOKEN",
        name = "KEY_MANAGER_TOKEN",
        default_value = "autharie-root",
        long_help = "The token every request carries. The default is the dev mode root \
                     token from docker-compose and is not a credential; a real \
                     installation uses one scoped to generating and decrypting data \
                     keys."
    )]
    pub token: String,

    #[arg(
        long = "key-manager-mount",
        env = "KEY_MANAGER_MOUNT",
        name = "KEY_MANAGER_MOUNT",
        default_value = "transit",
        long_help = "Where the transit engine is mounted."
    )]
    pub mount: String,

    #[arg(
        long = "key-manager-key",
        env = "KEY_MANAGER_KEY",
        name = "KEY_MANAGER_KEY",
        default_value = "autharie-backups",
        long_help = "The key data keys are wrapped with. Empty means this installation \
                     wraps nothing, which is a decision rather than a default: it is \
                     logged as one."
    )]
    pub key: String,
}

impl Default for KeyManagerArgs {
    fn default() -> Self {
        Self {
            address: "http://localhost:8200".to_string(),
            token: "autharie-root".to_string(),
            mount: "transit".to_string(),
            key: "autharie-backups".to_string(),
        }
    }
}

/// Where a deployment's own DNS record is published.
///
/// Left empty, this installation publishes none: a deployment still gets
/// placed and torn down exactly as it does today, it simply gets no hostname
/// of its own. Filling in a zone and OVH credentials is four environment
/// variables and no code, the same way pointing archives at Scaleway is.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct OvhArgs {
    /// Where the OVH API answers. Regional: `eu`, `ca`, or the US endpoint --
    /// there is no default that is right for every account.
    #[arg(
        long = "ovh-endpoint",
        env = "OVH_ENDPOINT",
        default_value = "https://eu.api.ovh.com/1.0"
    )]
    pub endpoint: String,

    #[arg(
        long = "ovh-application-key",
        env = "OVH_APPLICATION_KEY",
        default_value = ""
    )]
    pub application_key: String,

    #[arg(
        long = "ovh-application-secret",
        env = "OVH_APPLICATION_SECRET",
        default_value = ""
    )]
    pub application_secret: String,

    #[arg(
        long = "ovh-consumer-key",
        env = "OVH_CONSUMER_KEY",
        default_value = ""
    )]
    pub consumer_key: String,

    /// The zone deployments get a record in, e.g. `autharie.fr`, and the
    /// domain their own hostname lives under either way -- see
    /// [`OvhArgs::domain`]. Empty means this installation was given neither.
    #[arg(long = "ovh-zone", env = "OVH_ZONE", default_value = "")]
    pub zone: String,
}

impl OvhArgs {
    /// What this installation was given to publish DNS records with, if
    /// anything. Requires every field: a zone with no credentials to sign
    /// requests can decide a hostname but cannot create the record behind it.
    pub fn config(&self) -> Option<autharie_ovh::OvhConfig> {
        autharie_ovh::OvhConfig {
            endpoint: self.endpoint.clone(),
            application_key: self.application_key.clone(),
            application_secret: self.application_secret.clone(),
            consumer_key: self.consumer_key.clone(),
            zone: self.zone.clone(),
        }
        .configured()
    }

    /// The domain a deployment's own hostname is decided under, if this
    /// installation was given one.
    ///
    /// Only the zone, not the rest of [`OvhArgs::config`]: deciding a
    /// deployment's hostname does not require anything that can sign an OVH
    /// request, only agreement on which domain it lives under. An
    /// installation with a zone but no credentials gets real-looking
    /// hostnames and no record to answer them -- a state worth allowing on
    /// the way to configuring OVH, not one this method rules out.
    pub fn domain(&self) -> Option<String> {
        let zone = self.zone.trim();
        (!zone.is_empty()).then(|| zone.to_string())
    }
}

/// Where the control plane's own wildcard certificate can be read from.
///
/// Left empty, this installation distributes none: a data plane keeps
/// whatever `gateway.tls.secretName` already means without one, exactly
/// today's behaviour. Both fields are required together -- a Secret is
/// meaningless without knowing which namespace it lives in.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct CertificateArgs {
    /// The Secret cert-manager (or whatever issues it) keeps the current
    /// certificate in, e.g. `autharie-fr-tls`.
    #[arg(
        long = "cert-secret-name",
        env = "CERT_SECRET_NAME",
        default_value = ""
    )]
    pub secret_name: String,

    /// The namespace that Secret lives in. Not necessarily the control
    /// plane's own -- in production this certificate is shared with the
    /// Gateway in front of the console and API, which predates this
    /// installation and lives in its own namespace.
    #[arg(
        long = "cert-secret-namespace",
        env = "CERT_SECRET_NAMESPACE",
        default_value = ""
    )]
    pub secret_namespace: String,
}

impl CertificateArgs {
    /// Where to read the current certificate from, if this installation was
    /// given a Secret to read it from at all.
    pub fn configured(&self) -> Option<(String, String)> {
        let name = self.secret_name.trim();
        let namespace = self.secret_namespace.trim();

        (!name.is_empty() && !namespace.is_empty())
            .then(|| (name.to_string(), namespace.to_string()))
    }
}

#[derive(Debug, Clone, Default, clap::Args)]
pub struct ReachabilityArgs {
    #[arg(
        long = "reachability-probe-via",
        env = "REACHABILITY_PROBE_VIA",
        default_value = ""
    )]
    pub probe_via: String,

    #[arg(
        long = "reachability-probe-ca-file",
        env = "REACHABILITY_PROBE_CA_FILE",
        default_value = ""
    )]
    pub probe_ca_file: String,
}

impl ReachabilityArgs {
    pub fn probe_settings(&self) -> Result<ProbeSettings, String> {
        let via = match self.probe_via.trim() {
            "" => None,
            value => Some(
                value
                    .parse::<ProbeVia>()
                    .map_err(|err| format!("REACHABILITY_PROBE_VIA: {err}"))?,
            ),
        };

        let ca = match self.probe_ca_file.trim() {
            "" => None,
            path => Some(
                load_probe_ca(path).map_err(|err| format!("REACHABILITY_PROBE_CA_FILE: {err}"))?,
            ),
        };

        Ok(ProbeSettings { via, ca })
    }
}

/// Where this installation's Quickwit search API answers, if it has one.
///
/// Left empty, the search endpoint says so plainly (`ApiError::Conflict`)
/// rather than the request failing to connect somewhere -- the same "not
/// configured is a first-class state" idea V1 applied to Herald's own
/// `--quickwit-url`.
#[derive(Debug, Clone, Default, clap::Args)]
pub struct QuickwitArgs {
    /// Quickwit's own address, e.g. `http://quickwit:7280`.
    #[arg(long = "quickwit-url", env = "QUICKWIT_URL", default_value = "")]
    pub url: String,
}

impl QuickwitArgs {
    pub fn configured(&self) -> Option<String> {
        let url = self.url.trim();
        (!url.is_empty()).then(|| url.trim_end_matches('/').to_string())
    }
}

impl Default for ObjectStoreArgs {
    fn default() -> Self {
        Self {
            endpoint: None,
            region: "us-east-1".to_string(),
            bucket: "autharie-backups".to_string(),
            access_key_id: "autharie".to_string(),
            secret_access_key: "autharieautharie".to_string(),
            force_path_style: true,
            encryption: "managed".to_string(),
            announcement_image_bucket: "autharie-announcements".to_string(),
        }
    }
}

#[derive(clap::Args, Debug, Clone)]
pub struct DataPlaneArgs {
    #[arg(
        long = "dataplane-heartbeat-window",
        env = "DATAPLANE_HEARTBEAT_WINDOW_SECONDS",
        name = "DATAPLANE_HEARTBEAT_WINDOW_SECONDS",
        default_value = "90",
        long_help = "How many seconds a data plane may go without reporting before \
                     placement stops selecting it. Should be a small multiple of \
                     Herald's poll interval: one missed cycle is a blip, three is a \
                     cluster that is gone."
    )]
    pub heartbeat_window_seconds: i64,

    #[arg(
        long = "default-region",
        env = "DEFAULT_REGION",
        name = "DEFAULT_REGION",
        default_value = "local",
        long_help = "Region used when a deployment request does not name one. A \
                     requested region is always honoured; this only fills in a \
                     missing one, and is configuration rather than a constant \
                     buried in the domain."
    )]
    pub default_region: String,

    #[arg(
        long = "deleted-retention-days",
        env = "DELETED_RETENTION_DAYS",
        name = "DELETED_RETENTION_DAYS",
        default_value = "30",
        long_help = "How many days a deployment whose tear-down was confirmed is kept \
                     before its row and its action history are removed. Only applies \
                     once the data plane has confirmed: one still waiting is one that \
                     needs attention, and is never purged. Zero disables the purge."
    )]
    pub deleted_retention_days: i64,

    #[arg(
        long = "provisioning-timeout-minutes",
        env = "PROVISIONING_TIMEOUT_MINUTES",
        name = "PROVISIONING_TIMEOUT_MINUTES",
        default_value = "30",
        long_help = "How long a data plane that has never reported is still believed to \
                     be coming up. A dedicated plane is placed on while provisioning, \
                     because that is the state every one passes through before its \
                     Herald reports; past this, a plane that has still never reported \
                     is not coming up, and placing on it chooses an outcome nobody \
                     wants over an error message."
    )]
    pub provisioning_timeout_minutes: i64,

    #[arg(
        long = "dataplane-upgrade-min-version",
        env = "DATAPLANE_UPGRADE_MIN_VERSION",
        name = "DATAPLANE_UPGRADE_MIN_VERSION",
        long_help = "The oldest operator/chart version, as a data plane reports it in its \
                     heartbeat, whose Herald can be sent a data plane upgrade. An older \
                     Herald cannot read an action addressed to no deployment. Unset by \
                     default, and while unset every request to upgrade a data plane is \
                     refused, as is one for a data plane that reports no version."
    )]
    pub upgrade_min_version: Option<Version>,

    #[arg(
        long = "dataplane-release-registry",
        env = "DATAPLANE_RELEASE_REGISTRY",
        name = "DATAPLANE_RELEASE_REGISTRY",
        default_value = "https://ghcr.io",
        long_help = "The registry the data plane images are published to. The versions \
                     offered for a data plane upgrade are the tags the operator, Herald \
                     and Genesis images all carry there. Empty to offer none."
    )]
    pub release_registry: String,

    #[arg(
        long = "dataplane-release-repository",
        env = "DATAPLANE_RELEASE_REPOSITORY",
        name = "DATAPLANE_RELEASE_REPOSITORY",
        default_value = "autharie/autharie",
        long_help = "The repository the data plane images share as a prefix in \
                     DATAPLANE_RELEASE_REGISTRY: `-operator`, `-herald` and `-genesis` \
                     are appended to it."
    )]
    pub release_repository: String,
}

impl Default for DataPlaneArgs {
    fn default() -> Self {
        Self {
            heartbeat_window_seconds: 90,
            default_region: "local".to_string(),
            deleted_retention_days: 30,
            provisioning_timeout_minutes: 30,
            upgrade_min_version: None,
            release_registry: "https://ghcr.io".to_string(),
            release_repository: "autharie/autharie".to_string(),
        }
    }
}

impl From<DataPlaneArgs> for DataPlaneConfig {
    fn from(value: DataPlaneArgs) -> Self {
        Self {
            heartbeat_window: chrono::Duration::seconds(value.heartbeat_window_seconds),
            deleted_retention: chrono::Duration::days(value.deleted_retention_days),
            provisioning_timeout: chrono::Duration::minutes(value.provisioning_timeout_minutes),
        }
    }
}

impl Default for AuthArgs {
    fn default() -> Self {
        Self {
            issuer: "http://localhost:8888/realms/autharie".to_string(),
            token_issuers: Vec::new(),
            audiences: Vec::new(),
        }
    }
}

#[derive(clap::Args, Debug, Clone)]
pub struct AuthArgs {
    #[arg(
        long = "auth-issuer",
        env = "AUTH_ISSUER",
        name = "AUTH_ISSUER",
        default_value = "http://localhost:8888/realms/autharie",
        long_help = "The issuer URL to use for authentication"
    )]
    pub issuer: String,
    #[arg(
        long = "auth-token-issuer",
        env = "AUTH_TOKEN_ISSUER",
        name = "AUTH_TOKEN_ISSUER",
        value_delimiter = ',',
        long_help = "Comma-separated values of `iss` the API accepts besides --auth-issuer (and the Herald issuer). \
                     Set it when tokens carry another host than the one the API reaches the \
                     realm on, since FerrisKey derives `iss` from the host a token is requested on"
    )]
    pub token_issuers: Vec<String>,
    #[arg(
        long = "auth-audience",
        env = "AUTH_AUDIENCE",
        name = "AUTH_AUDIENCE",
        value_delimiter = ',',
        long_help = "Comma-separated audiences the API accepts; a token must carry at least one. \
                     Defaults to the realm audience FerrisKey puts in its access tokens, \
                     `<realm>-realm`, derived from --auth-issuer"
    )]
    pub audiences: Vec<String>,
}

impl AuthArgs {
    /// Heralds get their tokens from the issuer the bootstrapper installs them
    /// with, and FerrisKey puts the host a token was requested on into `iss`,
    /// so that host has to be accepted alongside `--auth-issuer`.
    fn config_accepting(self, herald_issuer: Option<String>) -> AuthConfig {
        let mut config = AuthConfig::from(self);
        config.token_issuers.extend(herald_issuer);
        config
    }
}

impl From<AuthArgs> for AuthConfig {
    fn from(value: AuthArgs) -> Self {
        Self {
            issuer: value.issuer,
            token_issuers: value.token_issuers,
            audiences: value.audiences,
        }
    }
}

#[derive(clap::Args, Debug, Clone)]
pub struct LogArgs {
    #[arg(
        long = "log-filter",
        env = "LOG_FILTER",
        name = "LOG_FILTER",
        long_help = "The log filter to use\nhttps://docs.rs/tracing-subscriber/latest/tracing_subscriber/filter/struct.EnvFilter.html#directives",
        default_value = "info"
    )]
    pub filter: String,
    #[arg(
        long = "log-json",
        env = "LOG_JSON",
        name = "LOG_JSON",
        long_help = "Whether to log in JSON format"
    )]
    pub json: bool,
    #[arg(
        long = "otlp-endpoint",
        env = "OTEL_EXPORTER_OTLP_ENDPOINT",
        name = "OTEL_EXPORTER_OTLP_ENDPOINT",
        long_help = "The OTLP gRPC endpoint traces and logs are exported to, such as http://collector:4317. Nothing is exported when it is unset"
    )]
    pub otlp_endpoint: Option<String>,
}

impl Default for LogArgs {
    fn default() -> Self {
        Self {
            filter: "info".to_string(),
            json: false,
            otlp_endpoint: None,
        }
    }
}

#[derive(clap::Args, Debug, Clone)]
pub struct ServerArgs {
    #[arg(
        short,
        long,
        env,
        num_args = 0..,
        value_delimiter = ',',
        long_help = "Comma-separated list of origins allowed by CORS",
    )]
    pub allowed_origins: Vec<String>,
    #[arg(
        short = 'H',
        long = "server-host",
        env = "SERVER_HOST",
        name = "SERVER_HOST",
        default_value = "0.0.0.0",
        long_help = "The host to run the application on"
    )]
    pub host: String,
    #[arg(
        short = 'P',
        long = "server-port",
        env = "SERVER_PORT",
        name = "SERVER_PORT",
        default_value_t = 3456,
        long_help = "The port to run the application on"
    )]
    pub port: u16,
    #[command(flatten)]
    pub tls: Option<ServerTlsArgs>,
}

#[derive(clap::Args, Debug, Clone)]
#[group(requires_all = ["SERVER_TLS_CERT", "SERVER_TLS_KEY"])]
pub struct ServerTlsArgs {
    #[arg(
        long = "server-tls-cert",
        env = "SERVER_TLS_CERT",
        name = "SERVER_TLS_CERT",
        long_help = "Path to the TLS cert file in PEM format",
        required = false
    )]
    pub cert: PathBuf,
    #[arg(
        long = "server-tls-key",
        env = "SERVER_TLS_KEY",
        name = "SERVER_TLS_KEY",
        long_help = "Path to the TLS key file in PEM format",
        required = false
    )]
    pub key: PathBuf,
}

impl Default for ServerArgs {
    fn default() -> Self {
        Self {
            allowed_origins: vec![],
            host: "0.0.0.0".into(),
            port: 3333,
            tls: None,
        }
    }
}

#[derive(clap::Args, Debug, Clone)]
pub struct DatabaseArgs {
    #[arg(
        long = "database-host",
        env = "DATABASE_HOST",
        default_value = "localhost",
        name = "DATABASE_HOST",
        long_help = "The database host to use"
    )]
    pub host: String,
    #[arg(
        long = "database-name",
        env = "DATABASE_NAME",
        default_value = "autharie",
        name = "DATABASE_NAME",
        long_help = "The database name to use"
    )]
    pub name: String,
    #[arg(
        long = "database-password",
        env = "DATABASE_PASSWORD",
        default_value = "autharie",
        name = "DATABASE_PASSWORD",
        long_help = "The database password to use"
    )]
    pub password: String,
    #[arg(
        long = "database-port",
        env = "DATABASE_PORT",
        default_value_t = 5432,
        name = "DATABASE_PORT",
        long_help = "The database port to use"
    )]
    pub port: u16,
    #[arg(
        long = "database-user",
        env = "DATABASE_USER",
        default_value = "autharie",
        name = "DATABASE_USER",
        long_help = "The database user to use"
    )]
    pub user: String,
}

impl Default for DatabaseArgs {
    fn default() -> Self {
        Self {
            host: "localhost".to_string(),
            name: "autharie".to_string(),
            password: "autharie".to_string(),
            port: 5432,
            user: "autharie".to_string(),
        }
    }
}

impl From<Url> for DatabaseArgs {
    fn from(value: Url) -> Self {
        Self {
            host: value
                .host()
                .unwrap_or(url::Host::Domain("localhost"))
                .to_string(),
            name: value.path().to_string(),
            password: value.password().unwrap_or("").to_string(),
            port: value.port().unwrap_or(5432),
            user: value.username().to_string(),
        }
    }
}

impl From<DatabaseArgs> for DatabaseConfig {
    fn from(value: DatabaseArgs) -> Self {
        Self {
            host: value.host,
            name: value.name,
            password: value.password,
            port: value.port,
            username: value.user,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_set() {
        let log = LogArgs::default();
        assert_eq!(log.filter, "info");
        assert!(!log.json);
        assert!(log.otlp_endpoint.is_none());

        let db = DatabaseArgs::default();
        assert_eq!(db.host, "localhost");
        assert_eq!(db.name, "autharie");
        assert_eq!(db.password, "autharie");
        assert_eq!(db.port, 5432);
        assert_eq!(db.user, "autharie");

        let server = ServerArgs::default();
        assert_eq!(server.host, "0.0.0.0");
        assert_eq!(server.port, 3333);
        assert!(server.allowed_origins.is_empty());
    }

    #[test]
    fn customer_cloud_is_off_by_default_and_defaults_match_the_flags() {
        let parsed = Args::try_parse_from(["autharie"]).expect("no arguments parse");
        let defaults = CustomerCloudArgs::default();

        assert!(!parsed.customer_cloud.enabled);
        assert!(!parsed.customer_cloud_active());
        assert_eq!(
            parsed.customer_cloud.scaleway_url,
            "https://api.scaleway.com"
        );
        assert_eq!(parsed.customer_cloud.scaleway_url, defaults.scaleway_url);
        assert_eq!(parsed.customer_cloud.worker_interval_seconds, 15);
        assert_eq!(parsed.customer_cloud.claim_lease_seconds, 180);
        assert_eq!(parsed.customer_cloud.chart, defaults.chart);
        assert_eq!(parsed.customer_cloud.chart_version, None);
        assert_eq!(parsed.customer_cloud.helm_binary, PathBuf::from("helm"));
        assert_eq!(parsed.customer_cloud.poll_interval_seconds, 15);
        assert_eq!(parsed.customer_cloud.poll_attempts, 80);
        assert_eq!(parsed.customer_cloud.herald_issuer, None);
    }

    #[test]
    fn the_token_checks_default_to_the_issuer_and_the_realm_audience() {
        let parsed = Args::try_parse_from(["autharie"]).expect("no arguments parse");

        assert!(parsed.auth.token_issuers.is_empty());
        assert!(parsed.auth.audiences.is_empty());
    }

    #[test]
    fn token_issuers_and_audiences_are_comma_separated() {
        let parsed = Args::try_parse_from([
            "autharie",
            "--auth-token-issuer",
            "http://a.test/realms/r,http://b.test/realms/r",
            "--auth-audience",
            "autharie-realm,autharie-api",
        ])
        .expect("arguments parse");

        assert_eq!(
            parsed.auth.token_issuers,
            ["http://a.test/realms/r", "http://b.test/realms/r"]
        );
        assert_eq!(parsed.auth.audiences, ["autharie-realm", "autharie-api"]);
    }

    #[test]
    fn the_herald_issuer_is_accepted_as_a_token_issuer() {
        let mut args = Args::try_parse_from([
            "autharie",
            "--auth-issuer",
            "http://ferriskey-api:3333/realms/autharie",
            "--auth-token-issuer",
            "http://localhost:3334/realms/autharie",
        ])
        .expect("arguments parse");

        let without = AutharieConfig::from(args.clone());
        assert_eq!(
            without.auth.token_issuers,
            ["http://localhost:3334/realms/autharie"]
        );

        args.customer_cloud.herald_issuer = Some(" http://herald.test/realms/autharie ".into());
        let with = AutharieConfig::from(args);
        assert_eq!(
            with.auth.token_issuers,
            [
                "http://localhost:3334/realms/autharie",
                "http://herald.test/realms/autharie"
            ]
        );
        assert_eq!(
            with.auth.issuer,
            "http://ferriskey-api:3333/realms/autharie"
        );
    }

    fn platform_args(secret: &str, project: &str, control_plane_url: &str, admin: &str) -> Args {
        Args {
            platform_clusters: PlatformClustersArgs {
                enabled: true,
                scaleway_secret_key: Some(secret.to_string()),
                scaleway_project_id: Some(project.to_string()),
                ..PlatformClustersArgs::default()
            },
            customer_cloud: CustomerCloudArgs {
                control_plane_url: control_plane_url.to_string(),
                ..CustomerCloudArgs::default()
            },
            realm: RealmArgs {
                admin_url: "http://realm.test".to_string(),
                admin_username: admin.to_string(),
                ..RealmArgs::default()
            },
            ..Args::default()
        }
    }

    fn with_ovh(mut args: Args) -> Args {
        args.platform_ovh = PlatformOvhArgs {
            enabled: true,
            application_key: Some("ak".to_string()),
            application_secret: Some("as".to_string()),
            consumer_key: Some("ck".to_string()),
            project_id: Some("project".to_string()),
            ..PlatformOvhArgs::default()
        };
        args
    }

    #[test]
    fn ovhcloud_is_off_by_default_and_defaults_match_the_flags() {
        let parsed = Args::try_parse_from(["autharie"]).expect("no arguments parse");
        let defaults = PlatformOvhArgs::default();

        assert!(!parsed.platform_ovh.enabled);
        assert_eq!(parsed.platform_ovh.endpoint, defaults.endpoint);
        assert_eq!(parsed.platform_ovh.dev_flavor, "d2-4");
        assert_eq!(parsed.platform_ovh.starter_flavor, "d2-4");
        assert_eq!(parsed.platform_ovh.starter_nodes, 3);
        assert_eq!(parsed.platform_ovh.gateway_model, "s");
        assert_eq!(parsed.platform_ovh.kube_version, "1.36");
        assert_eq!(parsed.platform_ovh.plan, "free");
        assert!(parsed.ovh_kube_config().is_none());
    }

    #[test]
    fn ovhcloud_is_configured_only_with_platform_clusters_and_every_key() {
        let platform = || platform_args("key", "proj", "https://cp", "admin");
        let config = with_ovh(platform()).ovh_kube_config().expect("configured");
        assert_eq!(config.project_id, "project");
        assert_eq!(config.dev_flavor, "d2-4");
        assert_eq!(config.starter_nodes, 3);
        assert_eq!(config.consumer_key.expose(), "ck");

        let mut missing = with_ovh(platform());
        missing.platform_ovh.consumer_key = Some(" ".to_string());
        assert!(missing.ovh_kube_config().is_none());

        let mut no_platform = with_ovh(platform());
        no_platform.platform_clusters.enabled = false;
        assert!(no_platform.ovh_kube_config().is_none());
    }

    #[test]
    fn the_ovhcloud_keys_never_show_in_debug_output() {
        let args = with_ovh(Args::default());
        let shown = format!("{:?}", args.platform_ovh);
        assert!(!shown.contains("\"as\""), "{shown}");
        assert!(!shown.contains("\"ck\""), "{shown}");
    }

    #[test]
    fn platform_clusters_are_off_by_default_and_defaults_match_the_flags() {
        let parsed = Args::try_parse_from(["autharie"]).expect("no arguments parse");
        let defaults = PlatformClustersArgs::default();

        assert!(!parsed.platform_clusters.enabled);
        assert!(!parsed.platform_clusters_active());
        assert_eq!(parsed.platform_clusters.scaleway_secret_key, None);
        assert_eq!(parsed.platform_clusters.scaleway_project_id, None);
        assert_eq!(parsed.platform_clusters.gateway_type, None);
        assert_eq!(parsed.platform_clusters.launch_node_type, "DEV1-M");
        assert_eq!(parsed.platform_clusters.launch_min_nodes, 1);
        assert_eq!(parsed.platform_clusters.launch_max_nodes, 3);
        assert_eq!(parsed.platform_clusters.launch_volume_gib, 100);
        assert_eq!(parsed.platform_clusters.node_types, ["DEV1-M", "DEV1-L"]);
        assert_eq!(parsed.platform_clusters.limit_min_nodes, 1);
        assert_eq!(parsed.platform_clusters.limit_max_nodes, 3);
        assert_eq!(parsed.platform_clusters.limit_max_volume_gib, 100);
        assert_eq!(parsed.platform_clusters.fleet_max_nodes, 6);
        assert_eq!(parsed.platform_clusters.starter_node_type, "DEV1-M");
        assert_eq!(parsed.platform_clusters.starter_min_nodes, 2);
        assert_eq!(parsed.platform_clusters.starter_max_nodes, 2);
        assert_eq!(parsed.platform_clusters.starter_volume_gib, 40);
        assert_eq!(parsed.platform_clusters.dev_node_type, "DEV1-M");
        assert_eq!(parsed.platform_clusters.dev_min_nodes, 1);
        assert_eq!(parsed.platform_clusters.dev_max_nodes, 1);
        assert_eq!(parsed.platform_clusters.dev_volume_gib, 20);
        assert_eq!(
            parsed.platform_clusters.launch_min_nodes,
            defaults.launch_min_nodes
        );
        assert_eq!(
            parsed.platform_clusters.starter_volume_gib,
            defaults.starter_volume_gib
        );
        assert!(parsed.platform_clusters.clusters().is_none());
    }

    #[test]
    fn enabling_platform_clusters_without_what_they_need_says_what_is_missing() {
        assert!(
            platform_args(" ", "proj", "https://cp", "admin")
                .platform_clusters_blocker()
                .is_some()
        );
        assert!(
            platform_args("key", "", "https://cp", "admin")
                .platform_clusters_blocker()
                .is_some()
        );
        assert!(
            platform_args("key", "proj", " ", "admin")
                .platform_clusters_blocker()
                .is_some()
        );
        assert!(
            platform_args("key", "proj", "https://cp", "")
                .platform_clusters_blocker()
                .is_some()
        );
        assert!(!platform_args("key", "", "https://cp", "admin").platform_clusters_active());
        assert!(platform_args("key", "proj", "https://cp", "admin").platform_clusters_active());
    }

    #[test]
    fn platform_clusters_do_not_need_the_transit_key_nor_customer_cloud() {
        let args = Args {
            key_manager: KeyManagerArgs {
                key: " ".to_string(),
                ..KeyManagerArgs::default()
            },
            ..platform_args("key", "proj", "https://cp", "admin")
        };

        assert!(args.key_manager.config().is_none());
        assert!(!args.customer_cloud.enabled);
        assert!(args.platform_clusters_active());
        assert!(!args.customer_cloud_active());
        assert!(args.cluster_worker_active());
    }

    #[test]
    fn disabled_platform_clusters_stay_inactive_with_everything_configured() {
        let mut args = platform_args("key", "proj", "https://cp", "admin");
        args.platform_clusters.enabled = false;

        assert!(!args.platform_clusters_active());
        assert!(!args.cluster_worker_active());
        assert!(args.scaleway_config().platform.is_none());
    }

    #[test]
    fn the_platform_section_reaches_the_scaleway_config_with_its_overrides() {
        let mut args = platform_args(" key ", " proj ", "https://cp", "admin");
        args.platform_clusters.gateway_type = Some("VPC-GW-M".to_string());

        let platform = args.scaleway_config().platform.expect("platform section");

        assert_eq!(platform.account.project_id, "proj");
        assert_eq!(platform.account.secret_key.expose(), "key");
        assert_eq!(platform.gateway_type.as_deref(), Some("VPC-GW-M"));
    }

    #[test]
    fn the_chart_defaults_are_the_shapes_and_limits_of_the_spec() {
        let shapes = PlatformClustersArgs::default()
            .shapes()
            .expect("defaults within the limits");

        assert_eq!(shapes.limits.node_types, ["DEV1-M", "DEV1-L"]);
        assert_eq!((shapes.limits.min_nodes, shapes.limits.max_nodes), (1, 3));
        assert_eq!(shapes.limits.max_volume_gib, 100);
        assert_eq!(shapes.limits.fleet_max_nodes, 6);
        assert_eq!(
            shapes.launch,
            ClusterShape::new("DEV1-M", 1, 3, 100).expect("a shape")
        );
        assert_eq!(
            shapes.starter,
            ClusterShape::new("DEV1-M", 2, 2, 40).expect("a shape")
        );
    }

    #[test]
    fn the_node_types_come_from_a_comma_separated_list() {
        let parsed = Args::try_parse_from(["autharie", "--platform-node-types", "DEV1-M, DEV1-XL"])
            .expect("arguments parse");

        let shapes = parsed
            .platform_clusters
            .shapes()
            .expect("within the limits");

        assert_eq!(shapes.limits.node_types, ["DEV1-M", "DEV1-XL"]);
    }

    /// @spec-shape-18
    #[test]
    fn a_default_outside_the_limits_is_refused_naming_the_value() {
        let args = PlatformClustersArgs {
            launch_max_nodes: 10,
            ..PlatformClustersArgs::default()
        };

        let refused = args
            .shapes()
            .expect_err("the Launch default is above the limit");

        let message = refused.to_string();
        assert!(message.contains("launch"), "{message}");
        assert!(message.contains("max_nodes 10"), "{message}");
    }

    #[test]
    fn the_platform_secret_key_is_never_in_debug_output() {
        let args = platform_args("PLATFORM-SECRET-VALUE", "proj", "https://cp", "admin");

        let printed = format!("{args:?} {:?}", args.scaleway_config());

        assert!(!printed.contains("PLATFORM-SECRET-VALUE"));
        assert!(printed.contains("proj"));
    }

    #[test]
    fn platform_clusters_parse_from_their_flags() {
        let parsed = Args::try_parse_from([
            "autharie",
            "--platform-clusters-enabled",
            "--platform-scaleway-secret-key",
            "key",
            "--platform-scaleway-project-id",
            "proj",
            "--platform-launch-min-nodes",
            "4",
            "--platform-starter-volume-gib",
            "80",
        ])
        .expect("arguments parse");

        assert!(parsed.platform_clusters.enabled);
        assert_eq!(parsed.platform_clusters.launch_min_nodes, 4);
        assert_eq!(parsed.platform_clusters.starter_volume_gib, 80);
        assert!(parsed.platform_clusters.clusters().is_some());
    }

    #[test]
    fn the_herald_issuer_defaults_to_the_auth_issuer() {
        let args = CustomerCloudArgs {
            control_plane_url: " https://autharie.example ".to_string(),
            ..CustomerCloudArgs::default()
        };
        let auth = AuthArgs {
            issuer: "http://issuer.test".to_string(),
            token_issuers: Vec::new(),
            audiences: Vec::new(),
        };

        let config = args.helm_config(&auth);
        assert_eq!(config.herald_issuer, "http://issuer.test");
        assert_eq!(config.control_plane_url, "https://autharie.example");

        let own = CustomerCloudArgs {
            herald_issuer: Some("http://herald.test".to_string()),
            ..args
        };
        assert_eq!(own.helm_config(&auth).herald_issuer, "http://herald.test");

        let blank = CustomerCloudArgs {
            herald_issuer: Some("  ".to_string()),
            ..own
        };
        assert_eq!(blank.helm_config(&auth).herald_issuer, "http://issuer.test");
    }

    #[test]
    fn the_image_registry_and_tag_reach_the_chart_and_blank_means_unset() {
        let auth = AuthArgs {
            issuer: "http://issuer.test".to_string(),
            token_issuers: Vec::new(),
            audiences: Vec::new(),
        };
        let unset = CustomerCloudArgs::default().helm_config(&auth);
        assert_eq!(unset.image_registry, None);
        assert_eq!(unset.image_tag, None);

        let blank = CustomerCloudArgs {
            image_registry: Some(String::new()),
            image_tag: Some("  ".to_string()),
            chart_version: Some(String::new()),
            ..CustomerCloudArgs::default()
        }
        .helm_config(&auth);
        assert_eq!(blank.image_registry, None);
        assert_eq!(blank.image_tag, None);
        assert_eq!(blank.chart_version, None);

        let set = CustomerCloudArgs {
            image_registry: Some("registry.example".to_string()),
            image_tag: Some("sha-abc1234".to_string()),
            ..CustomerCloudArgs::default()
        }
        .helm_config(&auth);
        assert_eq!(set.image_registry.as_deref(), Some("registry.example"));
        assert_eq!(set.image_tag.as_deref(), Some("sha-abc1234"));
    }

    #[test]
    fn enabling_customer_cloud_without_what_it_needs_says_what_is_missing() {
        let enabled = |control_plane_url: &str, admin: &str, key: &str| Args {
            customer_cloud: CustomerCloudArgs {
                enabled: true,
                control_plane_url: control_plane_url.to_string(),
                ..CustomerCloudArgs::default()
            },
            realm: RealmArgs {
                admin_url: "http://realm.test".to_string(),
                admin_username: admin.to_string(),
                ..RealmArgs::default()
            },
            key_manager: KeyManagerArgs {
                key: key.to_string(),
                ..KeyManagerArgs::default()
            },
            ..Args::default()
        };

        assert!(enabled("", "admin", "k").customer_cloud_blocker().is_some());
        assert!(
            enabled("https://cp", "", "k")
                .customer_cloud_blocker()
                .is_some()
        );
        assert!(
            enabled("https://cp", "admin", " ")
                .customer_cloud_blocker()
                .is_some()
        );
        assert!(!enabled("", "admin", "k").customer_cloud_active());
        assert!(enabled("https://cp", "admin", "k").customer_cloud_active());
    }

    #[test]
    fn args_convert_to_config() {
        let args = Args {
            auth: AuthArgs {
                issuer: "http://issuer.test".to_string(),
                token_issuers: Vec::new(),
                audiences: Vec::new(),
            },
            ..Args::default()
        };

        let config: AutharieConfig = args.clone().into();
        assert_eq!(config.database.host, args.db.host);
        assert_eq!(config.database.name, args.db.name);
        assert_eq!(config.database.username, args.db.user);
        assert_eq!(config.auth.issuer, args.auth.issuer);
    }

    #[test]
    fn no_secret_configured_means_no_certificate_is_distributed() {
        assert!(CertificateArgs::default().configured().is_none());

        assert!(
            CertificateArgs {
                secret_name: "autharie-fr-tls".to_string(),
                secret_namespace: "".to_string(),
            }
            .configured()
            .is_none(),
            "a name with no namespace is not enough to read a Secret"
        );
    }

    #[test]
    fn a_name_and_namespace_together_are_configured() {
        let args = CertificateArgs {
            secret_name: "autharie-fr-tls".to_string(),
            secret_namespace: "default".to_string(),
        };

        assert_eq!(
            args.configured(),
            Some(("autharie-fr-tls".to_string(), "default".to_string()))
        );
    }

    #[test]
    fn billing_is_off_by_default_and_defaults_match_the_flags() {
        let parsed = Args::try_parse_from(["autharie"]).expect("no arguments parse");
        let defaults = BillingArgs::default();

        assert!(!parsed.billing.enabled);
        assert!(!defaults.enabled);
        assert_eq!(parsed.billing.first_period, None);
        assert_eq!(parsed.billing.return_url, None);
        assert_eq!(parsed.billing.stripe_secret_key, None);
        assert_eq!(parsed.billing.stripe_webhook_secret, None);
        assert_eq!(parsed.billing.stripe_api_base, "https://api.stripe.com");
        assert_eq!(parsed.billing.stripe_api_base, defaults.stripe_api_base);
        assert_eq!(
            parsed.billing.stripe_api_base,
            autharie_stripe::DEFAULT_API_BASE
        );
    }

    #[test]
    fn billing_reads_its_flags() {
        let parsed = Args::try_parse_from([
            "autharie",
            "--billing-enabled",
            "--billing-first-period",
            "2026-12",
            "--billing-return-url",
            "https://console.test/billing",
            "--stripe-secret-key",
            "sk_test_x",
            "--stripe-webhook-secret",
            "whsec_x",
            "--stripe-api-base",
            "http://stripe.test",
        ])
        .expect("the flags parse");

        assert!(parsed.billing.enabled);
        assert_eq!(parsed.billing.first_period.as_deref(), Some("2026-12"));
        assert_eq!(
            parsed.billing.return_url.as_deref(),
            Some("https://console.test/billing")
        );
        assert_eq!(
            parsed.billing.stripe_secret_key.as_deref(),
            Some("sk_test_x")
        );
        assert_eq!(
            parsed.billing.stripe_webhook_secret.as_deref(),
            Some("whsec_x")
        );
        assert_eq!(parsed.billing.stripe_api_base, "http://stripe.test");
    }

    #[test]
    fn billing_secrets_are_redacted_wherever_the_arguments_are_printed() {
        let args = Args {
            billing: BillingArgs {
                stripe_secret_key: Some("sk_test_do_not_print".to_string()),
                stripe_webhook_secret: Some("whsec_do_not_print".to_string()),
                ..BillingArgs::default()
            },
            ..Args::default()
        };

        for printed in [format!("{:?}", args.billing), format!("{args:?}")] {
            assert!(!printed.contains("sk_test_do_not_print"), "{printed}");
            assert!(!printed.contains("whsec_do_not_print"), "{printed}");
            assert!(printed.contains("[redacted]"), "{printed}");
        }
    }
}
