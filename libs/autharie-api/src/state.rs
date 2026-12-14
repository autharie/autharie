use std::sync::Arc;

use autharie_core::{
    AutharieConfig, AutharieService, CloudProviders, PlatformCatalog, PooledCredentialStore,
    cloud_credentials::ClusterResizers, create_service, dataplane::value_objects::PlatformBuilds,
};
use autharie_s3::S3ObjectStore;
use autharie_transit::TransitKeyProvider;
use tracing::{error, warn};

use crate::{
    args::Args,
    billing::BillingRuntime,
    certificate::KubeCertificateSource,
    dataplane_releases::DataplaneReleases,
    errors::ApiError,
    objectstore::{announcement_images, portal_images},
    quickwit::{QuickwitLogSearchIndex, QuickwitTraceSearchIndex},
    support::SupportRuntime,
};

#[derive(Clone)]
pub struct AppState {
    #[allow(unused)]
    pub args: Arc<Args>,

    #[allow(unused)]
    pub service: AutharieService,

    /// Where the current certificate can be read from, when this
    /// installation was given one. `None` the same way a missing
    /// `DnsProvider` is: nothing that reads this fails, it simply has
    /// nothing to distribute.
    pub certificate_source: Option<Arc<KubeCertificateSource>>,

    /// Where log search answers from, when this installation runs Quickwit.
    /// `None` for an installation that has not configured `--quickwit-url`:
    /// the search endpoint refuses plainly rather than the request failing to
    /// connect somewhere.
    pub quickwit_search: Option<Arc<QuickwitLogSearchIndex>>,

    /// Where trace search answers from -- the same Quickwit deployment as
    /// `quickwit_search`, under `traces-{organisation_id}` rather than
    /// `logs-{organisation_id}`, so it shares that field's `--quickwit-url`
    /// and its `None`-means-unconfigured shape.
    pub quickwit_traces: Option<Arc<QuickwitTraceSearchIndex>>,

    pub billing: Option<Arc<BillingRuntime>>,
    pub support: Option<Arc<SupportRuntime>>,

    /// Where the data plane versions an upgrade may target are read from.
    /// `None` when no registry is configured: the version list then refuses
    /// plainly, as quickwit_search does.
    pub dataplane_releases: Option<Arc<DataplaneReleases>>,

    pub dump_store: Option<S3ObjectStore>,
}

pub fn customer_cloud_providers(
    args: &Args,
    service: &AutharieService,
    keys: Option<&TransitKeyProvider>,
) -> CloudProviders {
    if !args.customer_cloud.enabled {
        return CloudProviders::Unconfigured;
    }

    if let Some(blocker) = args.customer_cloud_blocker() {
        error!(
            blocker,
            "customer cloud is enabled but cannot run: it stays off"
        );
        return CloudProviders::Unconfigured;
    }

    let Some(keys) = keys else {
        error!(
            "customer cloud is enabled but the key manager client could not be built: it stays off"
        );
        return CloudProviders::Unconfigured;
    };

    let credentials = PooledCredentialStore::new(service.pool().clone(), Arc::new(keys.clone()));
    match CloudProviders::scaleway(&args.customer_cloud.scaleway_config(), credentials) {
        Ok(providers) => providers,
        Err(error) => {
            error!(%error, "the Scaleway client could not be built: customer cloud stays off");
            CloudProviders::Unconfigured
        }
    }
}

pub fn customer_cluster_resizers(
    args: &Args,
    service: &AutharieService,
    keys: Option<&TransitKeyProvider>,
) -> ClusterResizers {
    if !args.customer_cloud_active() {
        return ClusterResizers::Unconfigured;
    }

    let Some(keys) = keys else {
        return ClusterResizers::Unconfigured;
    };

    let pool = service.pool().clone();
    let credentials = PooledCredentialStore::new(pool.clone(), Arc::new(keys.clone()));
    match ClusterResizers::scaleway(args.customer_cloud.scaleway_config(), credentials, pool) {
        Ok(resizers) => resizers,
        Err(error) => {
            error!(%error, "the Scaleway client could not be built: customer clusters cannot be resized");
            ClusterResizers::Unconfigured
        }
    }
}

fn platform_builds(args: &Args) -> Result<PlatformBuilds, ApiError> {
    let shapes =
        args.platform_clusters
            .shapes()
            .map_err(|error| ApiError::InternalServerError {
                reason: error.to_string(),
            })?;

    Ok(if args.platform_clusters_active() {
        PlatformBuilds::Available(
            shapes.with_regions(
                args.platform_clusters
                    .regions_with(&args.dataplane.default_region),
            ),
        )
    } else {
        PlatformBuilds::Unavailable
    })
}

fn platform_catalog(args: &Args) -> PlatformCatalog {
    if !args.platform_clusters_active() {
        return PlatformCatalog::Unconfigured;
    }

    match PlatformCatalog::scaleway(args.scaleway_config()) {
        Ok(catalog) => catalog,
        Err(error) => {
            error!(%error, "the Scaleway client could not be built: platform node types cannot be listed");
            PlatformCatalog::Unconfigured
        }
    }
}

fn platform_labels(args: &Args) -> Vec<String> {
    let Some(zone) = args.ovh.domain() else {
        return Vec::new();
    };

    [
        args.auth.issuer.as_str(),
        args.realm.admin_url.as_str(),
        args.customer_cloud.control_plane_url.as_str(),
        args.customer_cloud
            .herald_issuer
            .as_deref()
            .unwrap_or_default(),
        args.quickwit.url.as_str(),
        args.object_store.endpoint.as_deref().unwrap_or_default(),
        args.key_manager.address.as_str(),
    ]
    .into_iter()
    .filter_map(|url| autharie_core::dns::label_under_zone(url, &zone))
    .collect()
}

pub async fn state(args: Arc<Args>) -> Result<AppState, ApiError> {
    let builds = platform_builds(&args)?;
    let config: AutharieConfig = AutharieConfig::from(args.as_ref().clone());
    let keys = args
        .key_manager
        .config()
        .and_then(|(config, _)| TransitKeyProvider::new(config).ok());

    if args.realm.admin().is_none() {
        warn!(
            "no realm administrator is configured: invitations will not create accounts or send set-password emails"
        );
    }

    let service = create_service(config)
        .await
        .map_err(|e| ApiError::InternalServerError {
            reason: e.to_string(),
        })?
        // The one administrative capability the control plane holds on the
        // realm. Given here rather than read from the environment deeper in,
        // so an installation that has none is visible in the wiring.
        .administering(args.realm.admin())
        .with_domain(args.ovh.domain())
        .with_platform_labels(platform_labels(&args))
        .with_credential_keys(keys.clone());
    let cloud = customer_cloud_providers(&args, &service, keys.as_ref());
    let resizers = customer_cluster_resizers(&args, &service, keys.as_ref());
    let service = service
        .with_cloud_providers(cloud)
        .with_cluster_resizers(resizers)
        .with_platform_builds(builds)
        .with_platform_catalog(platform_catalog(&args))
        .with_announcement_images(announcement_images(&args))
        .with_portal_images(portal_images(&args));

    // Best-effort, like every other optional integration here: a cluster
    // this pod cannot reach, or a Secret that never turns up, means no
    // certificate is distributed -- not that the control plane fails to
    // start.
    let certificate_source = match args.certificate.configured() {
        Some((name, namespace)) => match KubeCertificateSource::from_env(name, namespace).await {
            Ok(source) => Some(Arc::new(source)),
            Err(error) => {
                warn!(%error, "the certificate source could not be built: no certificate will be distributed");
                None
            }
        },
        None => None,
    };

    let quickwit_search = args
        .quickwit
        .configured()
        .map(|url| Arc::new(QuickwitLogSearchIndex::new(url)));
    let quickwit_traces = args
        .quickwit
        .configured()
        .map(|url| Arc::new(QuickwitTraceSearchIndex::new(url)));

    let billing = BillingRuntime::from_args(&args.billing)?.map(Arc::new);
    let support = SupportRuntime::from_args(&args.support)?.map(Arc::new);
    let dataplane_releases = DataplaneReleases::from_args(&args.dataplane).map(Arc::new);
    let dump_store = match args.object_store.config() {
        Some(Ok(config)) => Some(S3ObjectStore::new(config)),
        _ => None,
    };

    Ok(AppState {
        args,
        service,
        certificate_source,
        quickwit_search,
        quickwit_traces,
        billing,
        support,
        dataplane_releases,
        dump_store,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::{Args, CustomerCloudArgs, DatabaseArgs, KeyManagerArgs, RealmArgs};
    use autharie_core::dataplane::{
        cloud_provider::{CatalogError, CredentialVerifier, Provider, ProviderCatalog},
        credential::{CloudCredentialId, SecretString},
        value_objects::Region,
    };
    use sqlx::postgres::PgPoolOptions;
    use std::sync::Arc;
    use tokio::time::{Duration, timeout};

    fn lazy_service() -> AutharieService {
        AutharieService::new(
            PgPoolOptions::new()
                .connect_lazy("postgres://user:pass@127.0.0.1:1/db")
                .expect("valid database url"),
        )
    }

    fn keys() -> TransitKeyProvider {
        let (config, _) = KeyManagerArgs::default().config().expect("wrapping is on");
        TransitKeyProvider::new(config).expect("a key manager client")
    }

    fn enabled_args() -> Args {
        Args {
            customer_cloud: CustomerCloudArgs {
                enabled: true,
                control_plane_url: "https://autharie.example".to_string(),
                ..CustomerCloudArgs::default()
            },
            realm: RealmArgs {
                admin_url: "http://realm.test".to_string(),
                admin_username: "admin".to_string(),
                ..RealmArgs::default()
            },
            ..Args::default()
        }
    }

    #[tokio::test]
    async fn with_customer_cloud_off_nothing_is_composed_and_creation_is_refused_readably() {
        let args = Args::default();
        let providers = customer_cloud_providers(&args, &lazy_service(), Some(&keys()));

        assert_eq!(providers, CloudProviders::Unconfigured);
        assert!(!args.customer_cloud_active());

        let refused = providers
            .offers(
                Provider::Scaleway,
                &CloudCredentialId(uuid::Uuid::new_v4()),
                &Region::new("fr-par"),
            )
            .await
            .expect_err("refused");
        assert!(matches!(&refused, CatalogError::Unavailable(reason)
            if reason == "no cloud provider is configured on this installation"));

        let verified = providers
            .verify(Provider::Scaleway, &SecretString::new("key"))
            .await;
        assert!(verified.is_err());
    }

    #[tokio::test]
    async fn enabled_without_its_prerequisites_stays_off() {
        let mut args = enabled_args();
        args.customer_cloud.control_plane_url = String::new();

        let providers = customer_cloud_providers(&args, &lazy_service(), Some(&keys()));

        assert_eq!(providers, CloudProviders::Unconfigured);
        assert!(!args.customer_cloud_active());
    }

    #[tokio::test]
    async fn enabled_with_its_prerequisites_composes_scaleway() {
        let args = enabled_args();

        let providers = customer_cloud_providers(&args, &lazy_service(), Some(&keys()));

        assert!(matches!(providers, CloudProviders::Scaleway(_)));
        assert!(args.customer_cloud_active());
    }

    #[tokio::test]
    async fn the_resizer_follows_customer_cloud_the_same_way() {
        let off = Args::default();
        let incomplete = {
            let mut args = enabled_args();
            args.customer_cloud.control_plane_url = String::new();
            args
        };
        let on = enabled_args();

        let resizers = |args: &Args, keys: Option<&TransitKeyProvider>| {
            customer_cluster_resizers(args, &lazy_service(), keys)
        };

        assert!(!resizers(&off, Some(&keys())).is_configured());
        assert!(!resizers(&incomplete, Some(&keys())).is_configured());
        assert!(!resizers(&on, None).is_configured());
        assert!(resizers(&on, Some(&keys())).is_configured());
    }

    #[tokio::test]
    async fn state_returns_error_on_invalid_db() {
        let args = Args {
            db: DatabaseArgs {
                host: "127.0.0.1".to_string(),
                port: 1,
                ..DatabaseArgs::default()
            },
            ..Args::default()
        };

        let result = timeout(Duration::from_millis(200), state(Arc::new(args))).await;
        assert!(matches!(result, Ok(Err(ApiError::InternalServerError { .. }))) || result.is_err());
    }

    #[test]
    fn the_hostnames_the_platform_is_configured_with_are_kept_from_deployments() {
        let mut args = Args::default();
        args.ovh.zone = "autharie.fr".to_string();
        args.auth.issuer = "https://id.autharie.fr/realms/autharie".to_string();
        args.customer_cloud.control_plane_url = "https://control.autharie.fr".to_string();
        args.quickwit.url = "http://quickwit.observability:7280".to_string();

        assert_eq!(platform_labels(&args), ["id", "control"]);
    }

    #[test]
    fn platform_builds_follow_the_platform_account_being_configured() {
        assert_eq!(
            platform_builds(&Args::default()).expect("defaults within the limits"),
            PlatformBuilds::Unavailable
        );
    }

    /// @spec-shape-18
    #[tokio::test]
    async fn defaults_outside_the_limits_stop_the_control_plane_before_it_connects() {
        let mut args = Args::default();
        args.platform_clusters.launch_max_nodes = 10;

        let Err(refused) = state(Arc::new(args)).await else {
            panic!("the control plane started with a default above the limits");
        };

        assert!(
            matches!(&refused, ApiError::InternalServerError { reason }
                if reason.contains("launch") && reason.contains("max_nodes 10")),
            "{refused}"
        );
    }

    #[test]
    fn without_a_zone_no_hostname_is_kept() {
        let mut args = Args::default();
        args.auth.issuer = "https://id.autharie.fr/realms/autharie".to_string();

        assert!(platform_labels(&args).is_empty());
    }
}
