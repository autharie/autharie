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
    init_logger,
    keys::ensure_wrapping_key,
    objectstore::ensure_archive_bucket,
    operators::{ensure_first_operator, warn_if_nobody_operates},
    purge::{purge_deleted_deployments, purge_expired_agent_credentials},
    router::router,
    run_server,
    state::state,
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
    init_logger(&args.log);

    info!("allowed origins: {:?}", args.server.allowed_origins);

    let probe_settings = args.reachability.probe_settings()?;

    let app_state = state(args.clone()).await?;

    // Before the warning below, and awaited rather than spawned: an
    // installation is not ready to answer a platform request until it is
    // settled who may make one, and the two racing would report that nobody
    // operates an installation that had just been given somebody.
    ensure_first_operator(args.clone(), app_state.clone()).await;
    warn_if_nobody_operates(app_state.clone()).await;

    tokio::spawn(purge_deleted_deployments(app_state.clone()));
    tokio::spawn(purge_expired_agent_credentials(app_state.clone()));
    tokio::spawn(purge_expired_iam_requests(app_state.service.clone()));
    tokio::spawn(close_billing_periods(app_state.clone()));
    tokio::spawn(ensure_archive_bucket(args.clone()));
    tokio::spawn(ensure_wrapping_key(args.clone()));
    tokio::spawn(reconcile_dns_records(app_state.clone()));
    tokio::spawn(run_restore_drills(app_state.clone()));
    tokio::spawn(run_heartbeat_signal_probe(app_state.clone()));
    tokio::spawn(run_deployment_reachability_probe(
        app_state.clone(),
        probe_settings,
    ));
    tokio::spawn(run_action_stuck_signal_probe(app_state.clone()));
    tokio::spawn(run_backup_signal_probe(app_state.clone()));
    tokio::spawn(run_drill_signal_probe(app_state.clone()));

    if args.customer_cloud_active() {
        tokio::spawn(run_customer_cluster_worker(args.clone(), app_state.clone()));
    } else if args.customer_cloud.enabled {
        error!("customer cloud is enabled but cannot run: no cluster will be built");
    }

    let router = router(app_state)?;

    let addr = get_addr(&args.server.host, args.server.port).await?;

    run_server(addr, router).await;

    Ok(())
}
