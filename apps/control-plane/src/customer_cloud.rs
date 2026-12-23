use std::{sync::Arc, time::Duration};

use autharie_api::{args::Args, shutdown::Passes, state::AppState};
use autharie_core::{
    FerrisKeyHeraldIdentities, HelmBootstrapper, HelmConfig, PooledCredentialStore,
    PooledDataPlanes, PooledInventory, PostgresClusterQueue, ScalewayProvisioner,
    clusters::{
        ClusterWorker, PlatformProvisioners, ProvisionReport, ReshapeReport, TEARDOWN_GRACE,
        TeardownReport, WorkerSettings, resolved_teardowns,
    },
    dataplane::{
        cloud_provider::Provider,
        credential::{CloudCredentialId, CloudCredentialStore, CredentialError, SecretString},
    },
    organisation::OrganisationId,
    signals::SignalKind,
};
use autharie_ovh::OvhKubeProvisioner;
use autharie_transit::TransitKeyProvider;
use chrono::Utc;
use tokio::time::{MissedTickBehavior, interval};
use tracing::{error, info, instrument, warn};

pub async fn run_customer_cluster_worker(args: Arc<Args>, state: AppState) {
    if !args.cluster_worker_active() {
        return;
    }

    let Some(worker) = build_worker(&args, &state) else {
        return;
    };

    let every = args.customer_cloud.worker_interval();
    info!(
        seconds = every.as_secs(),
        "building and releasing customer clusters"
    );

    let overdue = PostgresClusterQueue::new(state.service.pool().clone());
    tokio::join!(
        provision_loop(&worker, every),
        reshape_loop(&worker, every),
        teardown_loop(&worker, every),
        overdue_teardown_loop(&overdue, &state)
    );
}

fn ticker(every: Duration) -> tokio::time::Interval {
    let mut ticker = interval(every);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    ticker
}

async fn provision_loop(worker: &Worker, every: Duration) {
    let mut passes = Passes::new(ticker(every));

    while passes.next().await {
        provision_customer_clusters_once(worker).await;
    }
}

async fn reshape_loop(worker: &Worker, every: Duration) {
    let mut passes = Passes::new(ticker(every));

    while passes.next().await {
        reshape_platform_clusters_once(worker).await;
    }
}

async fn teardown_loop(worker: &Worker, every: Duration) {
    let mut passes = Passes::new(ticker(every));

    while passes.next().await {
        release_customer_clusters_once(worker).await;
    }
}

const OVERDUE_EVERY: Duration = Duration::from_secs(60);

async fn overdue_teardown_loop(queue: &PostgresClusterQueue, state: &AppState) {
    let mut passes = Passes::new(ticker(OVERDUE_EVERY));

    while passes.next().await {
        signal_overdue_teardowns_once(queue, state).await;
    }
}

/// Opens a `teardown.overdue` signal for each deleted deployment whose cluster
/// still holds provider resources past the grace period, and closes the ones
/// whose cluster has released everything since.
#[instrument(name = "signal_overdue_teardowns", skip_all, fields(otel.kind = "internal"))]
async fn signal_overdue_teardowns_once(queue: &PostgresClusterQueue, state: &AppState) {
    let overdue = match queue.overdue_teardowns(TEARDOWN_GRACE).await {
        Ok(overdue) => overdue,
        Err(err) => {
            error!(%err, "listing the overdue teardowns failed, it is retried on the next pass");
            return;
        }
    };
    let open = match state
        .service
        .open_signal_keys(SignalKind::TeardownOverdue)
        .await
    {
        Ok(open) => open,
        Err(err) => {
            error!(%err, "listing the open overdue teardown signals failed, it is retried on the next pass");
            return;
        }
    };

    let now = Utc::now();
    for teardown in &overdue {
        warn!(
            deployment_id = %teardown.deployment_id.0,
            data_plane_id = %teardown.data_plane_id.0,
            provider = teardown.provider.as_str(),
            region = teardown.region.as_str(),
            "a deleted deployment's cluster still holds provider resources"
        );
        if let Err(err) = state.service.write_signal(teardown.signal(now)).await {
            error!(data_plane_id = %teardown.data_plane_id.0, %err, "failed to write an overdue teardown signal");
        }
    }
    for key in resolved_teardowns(&open, &overdue) {
        if let Err(err) = state.service.close_signal(key, now).await {
            error!(dedup_key = key, %err, "failed to close an overdue teardown signal");
        }
    }
}

#[instrument(name = "provision_customer_clusters", skip_all, fields(otel.kind = "internal"))]
async fn provision_customer_clusters_once(worker: &Worker) {
    match worker.provision_pending().await {
        Ok(report) if report == ProvisionReport::default() => {}
        Ok(report) => info!(?report, "provisioning customer clusters finished a pass"),
        Err(err) => error!(%err, "failed to provision customer clusters"),
    }
}

#[instrument(name = "reshape_platform_clusters", skip_all, fields(otel.kind = "internal"))]
async fn reshape_platform_clusters_once(worker: &Worker) {
    match worker.reshape_pending().await {
        Ok(report) if report == ReshapeReport::default() => {}
        Ok(report) => info!(?report, "reshaping platform clusters finished a pass"),
        Err(err) => error!(%err, "failed to reshape platform clusters"),
    }
}

#[instrument(name = "release_customer_clusters", skip_all, fields(otel.kind = "internal"))]
async fn release_customer_clusters_once(worker: &Worker) {
    match worker.teardown_released().await {
        Ok(report) if report == TeardownReport::default() => {}
        Ok(report) => info!(?report, "releasing customer clusters finished a pass"),
        Err(err) => error!(%err, "failed to release customer clusters"),
    }
}

enum Credentials {
    Pooled(PooledCredentialStore),
    Disabled,
}

impl CloudCredentialStore for Credentials {
    async fn put(
        &self,
        organisation_id: OrganisationId,
        provider: Provider,
        secret: SecretString,
    ) -> Result<CloudCredentialId, CredentialError> {
        match self {
            Self::Pooled(store) => store.put(organisation_id, provider, secret).await,
            Self::Disabled => Err(CredentialError::NotEnabled),
        }
    }

    async fn get_for_provisioning(
        &self,
        id: &CloudCredentialId,
    ) -> Result<SecretString, CredentialError> {
        match self {
            Self::Pooled(store) => store.get_for_provisioning(id).await,
            Self::Disabled => Err(CredentialError::NotEnabled),
        }
    }

    async fn delete(&self, id: &CloudCredentialId) -> Result<(), CredentialError> {
        match self {
            Self::Pooled(store) => store.delete(id).await,
            Self::Disabled => Err(CredentialError::NotEnabled),
        }
    }
}

type Bootstrapper = HelmBootstrapper<FerrisKeyHeraldIdentities, PooledDataPlanes>;

type Provisioners = PlatformProvisioners<
    ScalewayProvisioner<Credentials, PooledInventory, PooledDataPlanes, Bootstrapper>,
    OvhKubeProvisioner<PooledInventory, Bootstrapper>,
    PooledDataPlanes,
>;

type Worker = ClusterWorker<PostgresClusterQueue, Provisioners, FerrisKeyHeraldIdentities>;

fn build_worker(args: &Args, state: &AppState) -> Option<Worker> {
    let pool = state.service.pool().clone();

    let credentials = if args.customer_cloud_active() {
        let keys = args
            .key_manager
            .config()
            .and_then(|(config, _)| TransitKeyProvider::new(config).ok())?;
        Credentials::Pooled(PooledCredentialStore::new(pool.clone(), Arc::new(keys)))
    } else {
        Credentials::Disabled
    };
    let realm = args.realm.admin()?;

    let bootstrapper = || {
        HelmBootstrapper::new(
            FerrisKeyHeraldIdentities::new(realm.clone()),
            PooledDataPlanes::new(pool.clone()),
            HelmConfig {
                archives: args.object_store.archive_store(),
                ..args.customer_cloud.helm_config(&args.auth)
            },
        )
    };
    let scaleway = match ScalewayProvisioner::new(
        args.scaleway_config(),
        credentials,
        PooledInventory::new(pool.clone()),
        PooledDataPlanes::new(pool.clone()),
        bootstrapper(),
    ) {
        Ok(provisioner) => provisioner,
        Err(err) => {
            error!(%err, "the Scaleway client could not be built: no cluster is built");
            return None;
        }
    };
    let ovh = args.ovh_kube_config().and_then(|config| {
        OvhKubeProvisioner::new(config, PooledInventory::new(pool.clone()), bootstrapper())
            .inspect_err(|err| {
                error!(%err, "the OVHcloud client could not be built: no OVHcloud cluster is built");
            })
            .ok()
    });
    if args.platform_ovh.enabled && args.ovh_kube_config().is_none() {
        error!("OVHcloud is enabled but not fully configured: no OVHcloud cluster is built");
    }
    let provisioner = PlatformProvisioners::new(scaleway, ovh, PooledDataPlanes::new(pool.clone()));

    Some(ClusterWorker::new(
        PostgresClusterQueue::new(pool),
        provisioner,
        FerrisKeyHeraldIdentities::new(realm),
        WorkerSettings {
            heartbeat_deadline: Duration::from_secs(
                args.dataplane
                    .provisioning_timeout_minutes
                    .max(1)
                    .unsigned_abs()
                    .saturating_mul(60),
            ),
            ..args.customer_cloud.worker_settings()
        },
    ))
}

#[cfg(test)]
mod tests {
    use autharie_api::args::{CustomerCloudArgs, KeyManagerArgs, PlatformClustersArgs};
    use autharie_core::AutharieService;
    use sqlx::postgres::PgPoolOptions;
    use tokio::time::timeout;

    use super::*;

    fn state(args: &Arc<Args>) -> AppState {
        AppState {
            args: args.clone(),
            service: AutharieService::new(
                PgPoolOptions::new()
                    .connect_lazy("postgres://user:pass@127.0.0.1:1/db")
                    .expect("valid database url"),
            ),
            certificate_source: None,
            quickwit_search: None,
            quickwit_traces: None,
            billing: None,
            support: None,
            dataplane_releases: None,
            dump_store: None,
        }
    }

    #[tokio::test]
    async fn with_customer_cloud_off_the_worker_returns_at_once_and_runs_nothing() {
        let args = Arc::new(Args::default());

        let finished = timeout(
            Duration::from_millis(500),
            run_customer_cluster_worker(args.clone(), state(&args)),
        )
        .await;

        assert!(finished.is_ok());
        assert!(!args.customer_cloud_active());
    }

    #[tokio::test]
    async fn enabled_without_its_prerequisites_the_worker_returns_at_once() {
        let args = Arc::new(Args {
            customer_cloud: CustomerCloudArgs {
                enabled: true,
                ..CustomerCloudArgs::default()
            },
            ..Args::default()
        });

        let finished = timeout(
            Duration::from_millis(500),
            run_customer_cluster_worker(args.clone(), state(&args)),
        )
        .await;

        assert!(finished.is_ok());
        assert!(!args.customer_cloud_active());
    }

    #[tokio::test]
    async fn enabled_with_its_prerequisites_the_worker_keeps_running() {
        let args = Arc::new(Args {
            customer_cloud: CustomerCloudArgs {
                enabled: true,
                control_plane_url: "https://autharie.example".to_string(),
                ..CustomerCloudArgs::default()
            },
            realm: autharie_api::args::RealmArgs {
                admin_url: "http://realm.test".to_string(),
                admin_username: "admin".to_string(),
                ..Default::default()
            },
            ..Args::default()
        });

        let finished = timeout(
            Duration::from_millis(300),
            run_customer_cluster_worker(args.clone(), state(&args)),
        )
        .await;

        assert!(finished.is_err());
    }

    #[tokio::test]
    async fn platform_clusters_alone_keep_the_worker_running_without_a_transit_key() {
        let args = Arc::new(Args {
            customer_cloud: CustomerCloudArgs {
                control_plane_url: "https://autharie.example".to_string(),
                ..CustomerCloudArgs::default()
            },
            platform_clusters: PlatformClustersArgs {
                enabled: true,
                scaleway_secret_key: Some("secret".to_string()),
                scaleway_project_id: Some("project".to_string()),
                ..PlatformClustersArgs::default()
            },
            key_manager: KeyManagerArgs {
                key: " ".to_string(),
                ..KeyManagerArgs::default()
            },
            realm: autharie_api::args::RealmArgs {
                admin_url: "http://realm.test".to_string(),
                admin_username: "admin".to_string(),
                ..Default::default()
            },
            ..Args::default()
        });

        let finished = timeout(
            Duration::from_millis(300),
            run_customer_cluster_worker(args.clone(), state(&args)),
        )
        .await;

        assert!(finished.is_err());
        assert!(!args.customer_cloud_active());
        assert!(args.platform_clusters_active());
    }

    #[tokio::test]
    async fn platform_clusters_without_their_key_do_not_start_the_worker() {
        let args = Arc::new(Args {
            platform_clusters: PlatformClustersArgs {
                enabled: true,
                ..PlatformClustersArgs::default()
            },
            ..Args::default()
        });

        let finished = timeout(
            Duration::from_millis(500),
            run_customer_cluster_worker(args.clone(), state(&args)),
        )
        .await;

        assert!(finished.is_ok());
    }
}
