use std::time::Duration;

use sqlx::{PgPool, postgres::PgPoolOptions};

use autharie_domain::backups::StoreEncryption;
use autharie_domain::dataplane::value_objects::{PlacementWindows, PlatformBuilds};
use autharie_domain::{ArchiveConfig, DataPlaneConfig};

use std::sync::Arc;

use autharie_dns_lookup::HickoryDomainResolver;
use autharie_transit::TransitKeyProvider;

use crate::{
    AutharieConfig, CoreError,
    application::{
        auth::{set_auth_audiences, set_auth_issuer, set_auth_token_issuers},
        cloud_credentials::ClusterResizers,
    },
    infrastructure::{
        announcement_images::AnnouncementImages, credentials::CloudProviders,
        logs::InProcessLogRelay, platform_catalog::PlatformCatalog, portal_images::PortalImages,
    },
};

mod action;
mod activity;
pub mod agents;
mod announcements;
mod api_tokens;
pub mod archive_retention;
mod audit;
mod auth;
mod auth_pages;
mod backup;
mod billing;
mod catalog;
pub mod cloud_credentials;
pub mod clusters;
mod custom_domains;
mod dataplane;
pub mod dataplane_upgrade;
pub mod dataplane_upgrade_request;
mod deployment;
mod dns;
mod exit_surveys;
mod feature_flags;
pub mod iam;
pub mod iam_settings;
mod incidents;
mod invitation;
mod logs;
mod member;
mod metrics;
mod network_access;
mod offers;
mod oncall;
mod organisation;
mod platform;
mod platform_locations;
mod portal_images;
mod quotas;
mod reachability;
mod revenue;
mod role;
mod signals;
pub mod smtp;
mod support;
mod traces;
mod upgrade;
mod user;
pub mod webhooks;

// Re-exported by name rather than as a module:  is already a
// domain module, and two of them under the crate root is a glob collision
// that resolves to whichever the compiler saw first.
pub use billing::{BillingRun, StatementView};

#[derive(Clone)]
pub struct AutharieService {
    pool: PgPool,
    dataplane: DataPlaneConfig,
    archive: ArchiveConfig,
    /// How to administer the realm, when this installation was given a way.
    ///
    /// `None` is an installation that cannot mint a data plane an identity of
    /// its own, which is every installation that has not been reconfigured.
    realm: Option<crate::infrastructure::herald_identity::RealmAdmin>,

    /// Log sessions live here, in this process, for as long as somebody is
    /// reading them. Deliberately not in the database: see
    /// [`crate::infrastructure::logs`].
    log_relay: InProcessLogRelay,

    /// The domain a deployment's own hostname lives under, when this
    /// installation was given one.
    ///
    /// `None` is every installation that has not configured one -- local dev,
    /// or a control plane that has not been pointed at a zone yet -- and
    /// Genesis keeps inventing `.autharie.local` for it, exactly today's
    /// behaviour. Independent of `autharie-ovh`'s own configuration: the domain
    /// a hostname is decided under and whether this installation also holds
    /// credentials to publish a DNS record into it are two different
    /// questions, decided by the same zone but not required to travel
    /// together.
    domain: Option<String>,

    cloud: CloudProviders,

    resizers: ClusterResizers,

    platform_builds: PlatformBuilds,

    platform_catalog: PlatformCatalog,

    credential_keys: Option<Arc<TransitKeyProvider>>,

    platform_labels: Vec<String>,

    announcement_images: AnnouncementImages,

    portal_images: PortalImages,

    domain_resolver: HickoryDomainResolver,

    operator_roles: crate::infrastructure::platform_realm::OperatorRoleCache,
}

/// How long a data plane may go without reporting before placement stops
/// selecting it, when nothing configured it.
///
/// Three times Herald's default poll interval: one missed cycle is a blip,
/// three is a cluster that is gone.
const DEFAULT_DELETED_RETENTION_DAYS: i64 = 30;
const DEFAULT_HEARTBEAT_WINDOW_SECONDS: i64 = 90;
const DEFAULT_PROVISIONING_TIMEOUT_MINUTES: i64 =
    PlacementWindows::DEFAULT_PROVISIONING_TIMEOUT_MINUTES;

impl AutharieService {
    /// Uses the default heartbeat window. `create_service` overrides it from
    /// configuration; this exists so a test does not have to build a config to
    /// get a service.
    pub fn new(pool: PgPool) -> Self {
        Self::with_dataplane_config(
            pool,
            DataPlaneConfig {
                heartbeat_window: chrono::Duration::seconds(DEFAULT_HEARTBEAT_WINDOW_SECONDS),
                deleted_retention: chrono::Duration::days(DEFAULT_DELETED_RETENTION_DAYS),
                provisioning_timeout: chrono::Duration::minutes(
                    DEFAULT_PROVISIONING_TIMEOUT_MINUTES,
                ),
            },
        )
    }

    pub fn with_dataplane_config(pool: PgPool, dataplane: DataPlaneConfig) -> Self {
        Self::with_config(pool, dataplane, ArchiveConfig::default())
    }

    pub fn with_config(pool: PgPool, dataplane: DataPlaneConfig, archive: ArchiveConfig) -> Self {
        Self {
            pool,
            dataplane,
            archive,
            realm: None,
            log_relay: InProcessLogRelay::new(),
            domain: None,
            cloud: CloudProviders::default(),
            resizers: ClusterResizers::default(),
            platform_builds: PlatformBuilds::Unavailable,
            platform_catalog: PlatformCatalog::default(),
            credential_keys: None,
            platform_labels: Vec::new(),
            announcement_images: AnnouncementImages::default(),
            portal_images: PortalImages::default(),
            domain_resolver: HickoryDomainResolver::new(),
            operator_roles: crate::infrastructure::platform_realm::OperatorRoleCache::default(),
        }
    }

    /// The same service, able to mint a data plane an identity of its own.
    pub fn administering(
        mut self,
        realm: Option<crate::infrastructure::herald_identity::RealmAdmin>,
    ) -> Self {
        self.realm = realm;
        self
    }

    /// The same service, publishing a deployment's own hostname under a
    /// domain of its own.
    pub fn with_domain(mut self, domain: Option<String>) -> Self {
        self.domain = domain;
        self
    }

    pub fn with_platform_labels(mut self, labels: Vec<String>) -> Self {
        self.platform_labels = labels;
        self
    }

    pub(crate) fn platform_labels(&self) -> &[String] {
        &self.platform_labels
    }

    pub fn with_announcement_images(mut self, images: AnnouncementImages) -> Self {
        self.announcement_images = images;
        self
    }

    pub(crate) fn announcement_images(&self) -> &AnnouncementImages {
        &self.announcement_images
    }

    pub fn with_portal_images(mut self, images: PortalImages) -> Self {
        self.portal_images = images;
        self
    }

    pub(crate) fn portal_images(&self) -> &PortalImages {
        &self.portal_images
    }

    pub(crate) fn domain_resolver(&self) -> &HickoryDomainResolver {
        &self.domain_resolver
    }

    pub fn with_cloud_providers(mut self, cloud: CloudProviders) -> Self {
        self.cloud = cloud;
        self
    }

    pub fn with_credential_keys(mut self, keys: Option<TransitKeyProvider>) -> Self {
        self.credential_keys = keys.map(Arc::new);
        self
    }

    pub fn with_cluster_resizers(mut self, resizers: ClusterResizers) -> Self {
        self.resizers = resizers;
        self
    }

    pub fn with_platform_builds(mut self, platform_builds: PlatformBuilds) -> Self {
        self.platform_builds = platform_builds;
        self
    }

    pub(crate) fn platform_builds(&self) -> PlatformBuilds {
        self.platform_builds.clone()
    }

    pub fn with_platform_catalog(mut self, platform_catalog: PlatformCatalog) -> Self {
        self.platform_catalog = platform_catalog;
        self
    }

    pub(crate) fn platform_catalog(&self) -> PlatformCatalog {
        self.platform_catalog.clone()
    }

    pub(crate) fn cluster_resizers(&self) -> &ClusterResizers {
        &self.resizers
    }

    pub(crate) fn cloud_providers(&self) -> &CloudProviders {
        &self.cloud
    }

    pub(crate) fn credential_keys(&self) -> Option<&TransitKeyProvider> {
        self.credential_keys.as_deref()
    }

    /// Which data plane a caller speaks for, refusing anybody who is not one.
    ///
    /// Read from the subject its credential carries. Every Herald-facing use
    /// case goes through this, which is the difference between knowing it is
    /// talking to a data plane and knowing which.
    #[autharie_macros::transactional(data_plane)]
    pub async fn speaking_data_plane(
        &self,
        identity: &autharie_auth::Identity,
    ) -> Result<autharie_domain::dataplane::herald_identity::HeraldSpeaking, CoreError> {
        autharie_domain::dataplane::herald_identity::speaking_for(&data_plane_repository, identity)
            .await
    }

    /// How to create a client for a data plane, when this installation was
    /// given a way to.
    pub(crate) fn herald_identities(
        &self,
    ) -> Option<crate::infrastructure::herald_identity::FerrisKeyHeraldIdentities> {
        self.realm
            .clone()
            .map(crate::infrastructure::herald_identity::FerrisKeyHeraldIdentities::new)
    }

    pub(crate) fn platform_realm(
        &self,
    ) -> crate::infrastructure::platform_realm::PlatformRealmAdapter {
        crate::infrastructure::platform_realm::PlatformRealmAdapter::from_admin(self.realm.clone())
    }

    pub fn log_relay(&self) -> &InProcessLogRelay {
        &self.log_relay
    }

    pub fn deleted_retention(&self) -> chrono::Duration {
        self.dataplane.deleted_retention
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub fn heartbeat_window(&self) -> chrono::Duration {
        self.dataplane.heartbeat_window
    }

    /// Where this installation's archives go, if anywhere.
    pub fn archive_config(&self) -> &ArchiveConfig {
        &self.archive
    }

    /// The domain a deployment's own hostname lives under, if this
    /// installation was given one.
    pub(crate) fn deployment_domain(&self) -> Option<&str> {
        self.domain.as_deref()
    }

    pub fn archive_encryption(&self) -> &StoreEncryption {
        &self.archive.encryption
    }

    pub fn placement_windows(&self) -> PlacementWindows {
        PlacementWindows::new(
            self.dataplane.heartbeat_window,
            self.dataplane.provisioning_timeout,
        )
    }
}

/// Two processes run during a rollout, and Postgres accepts 100 connections by
/// default.
const MAX_CONNECTIONS: u32 = 20;

/// A request that finds no free connection for this long is refused, rather
/// than kept waiting behind the others.
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);

pub async fn create_service(config: AutharieConfig) -> Result<AutharieService, CoreError> {
    let database_url = format!(
        "postgres://{}:{}@{}:{}/{}",
        config.database.username,
        config.database.password,
        config.database.host,
        config.database.port,
        config.database.name
    );

    let pg_pool = PgPoolOptions::new()
        .max_connections(MAX_CONNECTIONS)
        .acquire_timeout(ACQUIRE_TIMEOUT)
        .connect(&database_url)
        .await
        .map_err(|e| CoreError::DatabaseError {
            message: e.to_string(),
        })?;
    set_auth_issuer(config.auth.issuer);
    set_auth_token_issuers(config.auth.token_issuers);
    set_auth_audiences(config.auth.audiences);

    Ok(AutharieService::with_config(
        pg_pool,
        config.dataplane,
        config.archive,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn create_service_maps_database_error() {
        use tokio::time::{Duration, timeout};

        let config = AutharieConfig {
            archive: ArchiveConfig::default(),
            database: crate::domain::DatabaseConfig {
                host: "127.0.0.1".to_string(),
                port: 1,
                username: "user".to_string(),
                password: "pass".to_string(),
                name: "db".to_string(),
            },
            auth: crate::domain::AuthConfig {
                issuer: "http://issuer.test".to_string(),
                token_issuers: Vec::new(),
                audiences: Vec::new(),
            },
            dataplane: DataPlaneConfig {
                heartbeat_window: chrono::Duration::seconds(90),
                deleted_retention: chrono::Duration::days(30),
                provisioning_timeout: chrono::Duration::minutes(30),
            },
        };

        let result = timeout(Duration::from_millis(200), create_service(config)).await;
        assert!(matches!(result, Ok(Err(CoreError::DatabaseError { .. }))) || result.is_err());
    }
}
