use std::sync::Arc;

mod customer_cloud;
mod iam_purge;
mod workers;

use autharie_api::{
    action_stuck_signal::run_action_stuck_signal_probe,
    args::Args,
    backup_signal::run_backup_signal_probe,
    billing_periods::close_billing_periods,
    deployment_reachability::run_deployment_reachability_probe,
    dns::reconcile_dns_records,
    drill::run_restore_drills,
    drill_signal::run_drill_signal_probe,
    get_addr,
    heartbeat_signal::run_heartbeat_signal_probe,
    keys::ensure_wrapping_key,
    objectstore::{archive_store, ensure_announcement_image_bucket, ensure_archive_bucket},
    oncall_paging::run_oncall_paging,
    oncall_purge::run_oncall_event_purge,
    purge::{purge_deleted_deployments, purge_expired_agent_credentials},
    retention::apply_backup_retention,
    router::router,
    run_server,
    signal_notifier::DiscordNotifier,
    signal_notifier_worker::run_signal_notifications,
    state::{AppState, state},
    support_worker::run_support_outbox,
    telemetry::init_telemetry,
    upgrade_deadline::fail_overdue_upgrades,
};
use clap::Parser;
use customer_cloud::run_customer_cluster_worker;
use iam_purge::purge_expired_iam_requests;
use tracing::{error, info};
use workers::supervise;

/// The workspace enables both `ring` and `aws-lc-rs` for rustls, and rustls
/// panics at the first handshake rather than pick one. For this binary that
/// happens at startup as soon as the OVH credentials and the certificate
/// source are configured, before the server listens.
///
/// See `apps/operator/src/main.rs`, where this was found first.
fn install_crypto_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

fn on_state<W>(
    name: &'static str,
    state: &AppState,
    worker: impl Fn(AppState) -> W + Send + 'static,
) where
    W: Future<Output = ()> + Send + 'static,
{
    let state = state.clone();
    tokio::spawn(supervise(name, move || worker(state.clone())));
}

fn on_args<W>(
    name: &'static str,
    args: &Arc<Args>,
    worker: impl Fn(Arc<Args>) -> W + Send + 'static,
) where
    W: Future<Output = ()> + Send + 'static,
{
    let args = Arc::clone(args);
    tokio::spawn(supervise(name, move || worker(Arc::clone(&args))));
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    install_crypto_provider();
    dotenvy::dotenv().ok();

    let args = Arc::new(Args::parse());
    let _telemetry = init_telemetry(&args.log, "autharie-control-plane")?;

    info!("allowed origins: {:?}", args.server.allowed_origins);

    let probe_settings = args.reachability.probe_settings()?;

    let app_state = state(args.clone()).await?;

    on_state("support outbox", &app_state, run_support_outbox);
    match DiscordNotifier::from_args(&args.discord_signals)? {
        Some(notifier) => {
            let notifier = Arc::new(notifier);
            on_state("signal notifications", &app_state, move |state| {
                run_signal_notifications(state, Arc::clone(&notifier))
            });
        }
        None => info!("no Discord webhook configured, signals are not posted"),
    }

    let archives = archive_store(&args);
    let retained = archives.clone();
    on_state("deployment purge", &app_state, move |state| {
        purge_deleted_deployments(state, archives.clone())
    });
    on_state("backup retention", &app_state, move |state| {
        apply_backup_retention(state, retained.clone())
    });
    on_state(
        "agent credential purge",
        &app_state,
        purge_expired_agent_credentials,
    );
    on_state("iam request purge", &app_state, |state| {
        purge_expired_iam_requests(state.service)
    });
    on_state("on-call event purge", &app_state, |state| {
        run_oncall_event_purge(state.service)
    });
    on_state("on-call paging", &app_state, run_oncall_paging);
    on_state("billing periods", &app_state, close_billing_periods);
    on_args("archive bucket", &args, ensure_archive_bucket);
    on_args(
        "announcement image bucket",
        &args,
        ensure_announcement_image_bucket,
    );
    on_args("wrapping key", &args, ensure_wrapping_key);
    on_state("dns records", &app_state, reconcile_dns_records);
    on_state("restore drills", &app_state, run_restore_drills);
    on_state("upgrade deadline", &app_state, fail_overdue_upgrades);
    on_state("heartbeat signal", &app_state, run_heartbeat_signal_probe);
    on_state("deployment reachability", &app_state, move |state| {
        run_deployment_reachability_probe(state, probe_settings.clone())
    });
    on_state(
        "action stuck signal",
        &app_state,
        run_action_stuck_signal_probe,
    );
    on_state("backup signal", &app_state, run_backup_signal_probe);
    on_state("drill signal", &app_state, run_drill_signal_probe);

    if args.cluster_worker_active() {
        let args = args.clone();
        on_state("customer clusters", &app_state, move |state| {
            run_customer_cluster_worker(args.clone(), state)
        });
    }
    if args.customer_cloud.enabled && !args.customer_cloud_active() {
        error!("customer cloud is enabled but cannot run: no customer cluster will be built");
    }
    if let Some(blocker) = args
        .platform_clusters
        .enabled
        .then(|| args.platform_clusters_blocker())
        .flatten()
    {
        error!(
            blocker,
            "platform clusters are enabled but cannot run: no platform cluster will be built"
        );
    }

    let router = router(app_state)?;

    let addr = get_addr(&args.server.host, args.server.port).await?;

    run_server(addr, router).await;

    Ok(())
}
