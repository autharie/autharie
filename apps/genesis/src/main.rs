use clap::Parser;
use genesis_core::application::dispatcher::EventDispatcher;
use genesis_core::application::handlers::agents::AgentsEventHandler;
use genesis_core::application::handlers::backup::BackupEventHandler;
use genesis_core::application::handlers::dataplane_upgrade::DataplaneUpgradeEventHandler;
use genesis_core::application::handlers::deployment::DeploymentEventHandler;
use genesis_core::application::handlers::drill::DrillEventHandler;
use genesis_core::application::handlers::dump_restore::DumpRestoreEventHandler;
use genesis_core::application::handlers::iam_request::IamRequestEventHandler;
use genesis_core::application::handlers::iam_settings::IamSettingsEventHandler;
use genesis_core::application::handlers::network_access::NetworkAccessEventHandler;
use genesis_core::application::handlers::smtp::SmtpEventHandler;
use genesis_core::application::handlers::upgrade::UpgradeEventHandler;
use genesis_core::application::handlers::webhooks::{
    WebhookRequestEventHandler, WebhooksEventHandler,
};
use genesis_core::domain::ports::{
    DatabaseProbe, DataplaneUpgradePort, EventConsumer, EventHandler, IdentityInstancePort,
    IdentityInstanceUpgradePort, OutcomePublisher,
};
use genesis_core::infrastructure::kubernetes::agents::KubeAgentsPort;
use genesis_core::infrastructure::kubernetes::dataplane_upgrade::KubeDataplaneUpgradePort;
use genesis_core::infrastructure::kubernetes::iam::KubeIamPort;
use genesis_core::infrastructure::kubernetes::identity_instance::{
    KubeIdentityInstancePort, OperatorAccess, TenantIsolation,
};
use genesis_core::infrastructure::kubernetes::identity_instance_upgrade::KubeIdentityInstanceUpgradePort;
use genesis_core::infrastructure::kubernetes::smtp::KubeSmtpPort;
use genesis_core::infrastructure::kubernetes::status_watcher::IdentityInstanceStatusWatcher;
use genesis_core::infrastructure::kubernetes::vacated_namespaces::VacatedNamespaces;
use genesis_core::infrastructure::kubernetes::webhooks::KubeWebhookPort;
use genesis_core::infrastructure::message_bus::consumer::IggyConsumer;
use genesis_core::infrastructure::message_bus::outcome_publisher::IggyOutcomePublisher;
use genesis_core::infrastructure::postgres::database_probe::SqlxDatabaseProbe;
use kube::Client;
use std::sync::Arc;
use tokio::signal::unix::{SignalKind, signal};
use tracing::{error, info};

use crate::args::Args;

pub mod args;

/// Picks the cryptography rustls will use, before anything opens a connection.
///
/// The whole workspace is built as one unit, so the `aws-lc-rs` the operator
/// needs for the AWS SDK is enabled here too, alongside the `ring` the
/// Kubernetes client brings. rustls refuses to guess between two providers and
/// says so by panicking -- at the first handshake, which for this binary is
/// building its Kubernetes client, three lines into `main`.
///
/// See `apps/operator/src/main.rs`, where this was found first.
fn install_crypto_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    install_crypto_provider();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "genesis=info,genesis_core=info".into()),
        )
        .init();

    dotenvy::dotenv().ok();

    let mut sigterm = signal(SignalKind::terminate())?;

    let args = Args::parse();
    let consumer_name = args.bus.iggy_consumer.clone();
    let iggy_url = args.bus.iggy_url.clone();

    // Not the URL: it carries the broker password.
    info!(consumer = %consumer_name, "starting genesis");

    let isolation = TenantIsolation::admitting(&args.tenants.ingress_namespaces);
    info!(isolation = ?isolation, "tenant network isolation");

    let kube = Client::try_default().await?;
    let operator_access = OperatorAccess::binding(
        args.operator.secrets_role.as_deref().unwrap_or_default(),
        args.operator.service_account.as_deref().unwrap_or_default(),
        args.operator.namespace.as_deref().unwrap_or_default(),
    );
    info!(operator_access = ?operator_access, "operator access to secrets");

    let identity_instance_port =
        KubeIdentityInstancePort::new(kube.clone(), isolation, operator_access);
    match identity_instance_port
        .bind_operator_where_instances_live()
        .await
    {
        Ok(bindings) if bindings.failed > 0 => error!(
            bound = bindings.bound,
            failed = bindings.failed,
            "the operator is not bound in every namespace that holds instances"
        ),
        Ok(bindings) => info!(
            namespaces = bindings.bound,
            "bound the operator where instances live"
        ),
        Err(failure) => {
            error!(error = %failure, "failed to bind the operator where instances live")
        }
    }
    let identity_instances: Arc<dyn IdentityInstancePort> = Arc::new(identity_instance_port);
    let upgrades: Arc<dyn IdentityInstanceUpgradePort> =
        Arc::new(KubeIdentityInstanceUpgradePort::new(kube.clone()));
    let dataplane_upgrades: Arc<dyn DataplaneUpgradePort> =
        Arc::new(KubeDataplaneUpgradePort::new(kube.clone()));
    let namespace = std::env::var("GENESIS_NAMESPACE")
        .ok()
        .filter(|namespace| !namespace.is_empty())
        .unwrap_or_else(|| kube.default_namespace().to_string());

    // Its own connection rather than the consumer's channel: the consumer owns
    // its channel for the lifetime of the run loop, and threading a publisher
    // through it would couple two things that fail independently.
    let publisher = Arc::new(IggyOutcomePublisher::connect(&iggy_url).await?);
    let outcomes: Arc<dyn OutcomePublisher> = publisher.clone();
    let webhook_port = Arc::new(KubeWebhookPort::new(kube.clone()));
    let agents_port = Arc::new(KubeAgentsPort::new(kube.clone()));
    let smtp_port = Arc::new(KubeSmtpPort::new(kube.clone()));
    let iam_port = Arc::new(KubeIamPort::new(kube.clone()));
    let database: Arc<dyn DatabaseProbe> = Arc::new(SqlxDatabaseProbe);

    let handlers: Vec<Arc<dyn EventHandler>> = vec![
        Arc::new(DeploymentEventHandler::create(identity_instances.clone())),
        Arc::new(DeploymentEventHandler::update(identity_instances.clone())),
        Arc::new(DeploymentEventHandler::restore(identity_instances.clone())),
        Arc::new(DeploymentEventHandler::stop(identity_instances.clone())),
        Arc::new(DeploymentEventHandler::start(identity_instances.clone())),
        Arc::new(DeploymentEventHandler::delete(
            identity_instances.clone(),
            outcomes.clone(),
        )),
        Arc::new(UpgradeEventHandler::new(upgrades.clone())),
        Arc::new(DataplaneUpgradeEventHandler::new(
            dataplane_upgrades,
            namespace,
        )),
        Arc::new(NetworkAccessEventHandler::new(identity_instances.clone())),
        Arc::new(IamSettingsEventHandler::new(identity_instances.clone())),
        Arc::new(WebhooksEventHandler::new(webhook_port.clone())),
        Arc::new(WebhookRequestEventHandler::rotate_secret(
            webhook_port.clone(),
        )),
        Arc::new(WebhookRequestEventHandler::retry_delivery(webhook_port)),
        Arc::new(AgentsEventHandler::new(agents_port)),
        Arc::new(SmtpEventHandler::new(smtp_port)),
        Arc::new(IamRequestEventHandler::new(Arc::clone(&iam_port))),
        Arc::new(BackupEventHandler::new(identity_instances.clone())),
        Arc::new(DrillEventHandler::new(
            identity_instances.clone(),
            database,
            outcomes.clone(),
        )),
        Arc::new(DumpRestoreEventHandler::new(
            identity_instances.clone(),
            outcomes.clone(),
        )),
    ];

    let dispatcher = Arc::new(EventDispatcher::new(handlers));
    let consumer = IggyConsumer::new(iggy_url, consumer_name, dispatcher);

    // Watching what the operator decided is the other half of Genesis's job,
    // and it is independent of the queue: a broker outage must not stop status
    // being observed, and an empty queue must not mean nothing is watched.
    let vacated = VacatedNamespaces::new(kube.clone());
    let watcher =
        IdentityInstanceStatusWatcher::new(kube, outcomes, publisher, iam_port, identity_instances);

    // Either ending is a Genesis that has stopped doing half its work, so
    // neither is survived: the pod exits and Kubernetes restarts it, which is
    // the recovery mechanism that already exists here.
    tokio::select! {
        result = consumer.run() => result?,
        result = watcher.run() => result?,
        _ = vacated.run() => {}
        // An event cut halfway is delivered again: its offset is only stored
        // once it has been handled.
        _ = sigterm.recv() => info!("received SIGTERM, shutting down"),
    }

    Ok(())
}
