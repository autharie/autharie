use std::sync::Arc;

mod customer_cloud;
mod iam_purge;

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
    state::state,
    support_worker::run_support_outbox,
    telemetry::init_telemetry,
    upgrade_deadline::fail_overdue_upgrades,
};
use clap::Parser;
use customer_cloud::run_customer_cluster_worker;
use iam_purge::purge_expired_iam_requests;
use tracing::{error, info};

/// The workspace enables both `ring` and `aws-lc-rs` for rustls, and rustls
/// panics at the first handshake rather than pick one. For this binary that
/// happens at startup as soon as the OVH credentials and the certificate
/// source are configured, before the server listens.
///
/// See `apps/operator/src/main.rs`, where this was found first.
fn install_crypto_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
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

    tokio::spawn(run_support_outbox(app_state.clone()));
    match DiscordNotifier::from_args(&args.discord_signals)? {
        Some(notifier) => {
            tokio::spawn(run_signal_notifications(
                app_state.clone(),
                Arc::new(notifier),
            ));
        }
        None => info!("no Discord webhook configured, signals are not posted"),
    }
    let archives = archive_store(&args);

    tokio::spawn(purge_deleted_deployments(
        app_state.clone(),
        archives.clone(),
    ));
    tokio::spawn(apply_backup_retention(app_state.clone(), archives));
    tokio::spawn(purge_expired_agent_credentials(app_state.clone()));
    tokio::spawn(purge_expired_iam_requests(app_state.service.clone()));
    tokio::spawn(run_oncall_event_purge(app_state.service.clone()));
    tokio::spawn(run_oncall_paging(app_state.clone()));
    tokio::spawn(close_billing_periods(app_state.clone()));
    tokio::spawn(ensure_archive_bucket(args.clone()));
    tokio::spawn(ensure_announcement_image_bucket(args.clone()));
    tokio::spawn(ensure_wrapping_key(args.clone()));
    tokio::spawn(reconcile_dns_records(app_state.clone()));
    tokio::spawn(run_restore_drills(app_state.clone()));
    tokio::spawn(fail_overdue_upgrades(app_state.clone()));
    tokio::spawn(run_heartbeat_signal_probe(app_state.clone()));
    tokio::spawn(run_deployment_reachability_probe(
        app_state.clone(),
        probe_settings,
    ));
    tokio::spawn(run_action_stuck_signal_probe(app_state.clone()));
    tokio::spawn(run_backup_signal_probe(app_state.clone()));
    tokio::spawn(run_drill_signal_probe(app_state.clone()));

    if args.cluster_worker_active() {
        tokio::spawn(run_customer_cluster_worker(args.clone(), app_state.clone()));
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
