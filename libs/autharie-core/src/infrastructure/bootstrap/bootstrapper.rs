use autharie_domain::{
    CoreError,
    dataplane::{
        blueprint::ClusterBlueprint,
        bootstrap::{BootstrapRequest, BootstrapTarget, ClusterBootstrapper},
        cloud_provider::Provider,
        herald_identity::{HeraldBinding, MintedHeraldIdentity},
        ports::{HeraldBindingStore, HeraldIdentityProvisioner},
        value_objects::DataPlaneId,
    },
};
use std::{path::Path, time::Duration};

use serde_json::{Value, json};
use tracing::{info, warn};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{
    config::{ArchiveStore, HelmConfig, HelmRelease},
    runner::{HelmOutcome, HelmRunner, TokioHelmRunner},
    workdir::Workdir,
};

const RELEASE: &str = "autharie-dataplane";
const NAMESPACE: &str = "autharie";
const KUBECONFIG_FILE: &str = "kubeconfig";
const VALUES_FILE: &str = "values.json";
const MIN_REDACTED_PART: usize = 8;
const PASSWORD_PART: usize = 32;
/// The Secret Herald writes the platform certificate into, the name the
/// freemium data plane was installed with.
const PLATFORM_TLS_SECRET: &str = "autharie-wildcard-tls";
const DEV_API_CPU: &str = "500m";
const LEAN_API_CPU: &str = "200m";
const DEV_API_MEMORY: &str = "128Mi";
const STARTER_API_CPU: &str = "500m";
const STARTER_API_MEMORY: &str = "512Mi";
const KEDA_RELEASE: &str = "keda";
/// Each KEDA pod with its memory request on a lean build, about 1.2 times what
/// it used on the first OVH Dev cluster (2026-12-17).
const LEAN_KEDA: [(&str, &str); 3] = [
    ("operator", "64Mi"),
    ("metricServer", "48Mi"),
    ("webhooks", "32Mi"),
];
const LEAN_KEDA_CPU: &str = "25m";
const ENVOY_GATEWAY_RELEASE: &str = "eg";
const LEAN_ENVOY_GATEWAY_CPU: &str = "25m";
const LEAN_ENVOY_GATEWAY_MEMORY: &str = "96Mi";
const LEAN_OPERATOR_MEMORY: &str = "64Mi";
const LEAN_ENVOY_MEMORY: &str = "64Mi";

pub struct HelmBootstrapper<I, B, R = TokioHelmRunner> {
    identities: I,
    bindings: B,
    runner: R,
    config: HelmConfig,
}

impl<I: HeraldIdentityProvisioner, B: HeraldBindingStore> HelmBootstrapper<I, B> {
    pub fn new(identities: I, bindings: B, config: HelmConfig) -> Self {
        let runner = TokioHelmRunner::new(config.helm_binary.clone(), config.timeout);
        Self {
            identities,
            bindings,
            runner,
            config,
        }
    }
}

impl<I: HeraldIdentityProvisioner, B: HeraldBindingStore, R: HelmRunner> HelmBootstrapper<I, B, R> {
    pub fn with_runner(identities: I, bindings: B, runner: R, config: HelmConfig) -> Self {
        Self {
            identities,
            bindings,
            runner,
            config,
        }
    }

    async fn install(
        &self,
        request: &BootstrapRequest,
        minted: &MintedHeraldIdentity,
    ) -> Result<(), CoreError> {
        let password = generate_password();
        let workdir = Workdir::create()?;
        let kubeconfig =
            workdir.write_private(KUBECONFIG_FILE, request.kubeconfig.expose().as_bytes())?;
        let mut secrets = vec![
            minted.secret.as_str(),
            request.kubeconfig.expose(),
            password.as_str(),
        ];
        if let Some(archives) = archives_for(&self.config, request.target) {
            secrets.push(archives.secret_access_key.expose());
        }

        for (index, prerequisite) in self.config.prerequisites.iter().enumerate() {
            let values = workdir.write_private(
                &format!("prerequisite-{index}.json"),
                prerequisite_values(prerequisite, request.target)
                    .to_string()
                    .as_bytes(),
            )?;
            let invocation = Invocation {
                release: &prerequisite.release,
                chart: &prerequisite.chart,
                repo: prerequisite.repo.as_deref(),
                version: Some(&prerequisite.version),
                namespace: &prerequisite.namespace,
            };
            let args = upgrade_args(&invocation, self.config.timeout, &kubeconfig, &values);
            self.run_step(
                &args,
                &workdir,
                &secrets,
                &format!("the prerequisite {}", prerequisite.release),
            )
            .await?;
        }

        let values = workdir.write_private(
            VALUES_FILE,
            values(
                &self.config,
                request.data_plane_id,
                request.target,
                minted,
                &password,
            )
            .to_string()
            .as_bytes(),
        )?;
        let args = helm_args(&self.config, &kubeconfig, &values);
        self.run_step(&args, &workdir, &secrets, "the data plane chart")
            .await
    }

    async fn run_step(
        &self,
        args: &[String],
        workdir: &Workdir,
        secrets: &[&str],
        what: &str,
    ) -> Result<(), CoreError> {
        let outcome = self.runner.run(args, workdir.path()).await?;

        if outcome.succeeded() {
            return Ok(());
        }

        Err(CoreError::InternalError(format!(
            "installing {what} failed (exit {}): {}",
            outcome
                .code
                .map_or_else(|| "signal".to_string(), |c| c.to_string()),
            redact(&outcome, secrets),
        )))
    }
}

struct Invocation<'a> {
    release: &'a str,
    chart: &'a str,
    repo: Option<&'a str>,
    version: Option<&'a str>,
    namespace: &'a str,
}

fn generate_password() -> Zeroizing<String> {
    let mut password = Zeroizing::new(String::with_capacity(2 * PASSWORD_PART));
    for _ in 0..2 {
        let mut buffer = Zeroizing::new([0u8; PASSWORD_PART]);
        password.push_str(Uuid::new_v4().simple().encode_lower(&mut *buffer));
    }
    password
}

/// A Dev cluster on OVHcloud runs on a `d2-4`, which has less room than a
/// Kapsule `DEV1-M` once its system pods are counted: 1970Mi allocatable
/// instead of 2274Mi, and OVH's own pods request 496Mi instead of 370Mi.
fn lean(target: BootstrapTarget) -> bool {
    matches!(
        target,
        BootstrapTarget::Platform {
            provider: Provider::Ovh,
            ..
        }
    )
}

pub(crate) fn prerequisite_values(prerequisite: &HelmRelease, target: BootstrapTarget) -> Value {
    let mut values = prerequisite.values.clone();
    if !lean(target) {
        return values;
    }
    if prerequisite.release == KEDA_RELEASE {
        for (pod, memory) in LEAN_KEDA {
            values["resources"][pod]["requests"] =
                json!({ "cpu": LEAN_KEDA_CPU, "memory": memory });
        }
    }
    if prerequisite.release == ENVOY_GATEWAY_RELEASE {
        values["deployment"]["envoyGateway"]["resources"]["requests"] = json!({
            "cpu": LEAN_ENVOY_GATEWAY_CPU,
            "memory": LEAN_ENVOY_GATEWAY_MEMORY,
        });
    }
    values
}

fn archives_for(config: &HelmConfig, target: BootstrapTarget) -> Option<&ArchiveStore> {
    match target {
        BootstrapTarget::Platform { .. } => config.archives.as_ref(),
        BootstrapTarget::Customer => None,
    }
}

pub(crate) fn values(
    config: &HelmConfig,
    id: DataPlaneId,
    target: BootstrapTarget,
    minted: &MintedHeraldIdentity,
    broker_password: &str,
) -> Value {
    let mut values = json!({
        "dataplane": { "id": id.0.to_string() },
        "controlPlane": {
            "url": config.control_plane_url,
            "auth": {
                "issuer": config.herald_issuer,
                "clientId": minted.binding.client_id,
                "clientSecret": minted.secret,
            },
        },
        "iggy": { "auth": { "password": broker_password } },
    });

    if let Some(archives) = archives_for(config, target) {
        values["objectStore"] = json!({
            "enabled": true,
            "endpoint": archives.endpoint.as_deref().unwrap_or_default(),
            "region": archives.region,
            "credentials": {
                "accessKeyId": archives.access_key_id,
                "secretAccessKey": archives.secret_access_key.expose(),
            },
        });
    }

    if let BootstrapTarget::Platform { blueprint, .. } = target {
        values["gateway"]["tls"] = json!({
            "secretName": PLATFORM_TLS_SECRET,
            "managed": true,
        });

        let api_requests = match blueprint {
            ClusterBlueprint::Launch => None,
            ClusterBlueprint::Dev if lean(target) => Some((LEAN_API_CPU, DEV_API_MEMORY)),
            ClusterBlueprint::Dev => Some((DEV_API_CPU, DEV_API_MEMORY)),
            ClusterBlueprint::Starter => Some((STARTER_API_CPU, STARTER_API_MEMORY)),
        };
        if let Some((cpu, memory)) = api_requests {
            values["sharedDatabase"] = json!({ "enabled": false });
            values["agents"] = json!({ "enabled": true });
            values["operator"] = json!({
                "ferriskeyApiResources": { "requests": { "cpu": cpu, "memory": memory } },
            });
        }
        if blueprint == ClusterBlueprint::Dev {
            values["gateway"]["service"] = json!({ "type": "ClusterIP" });
            values["gateway"]["hostPorts"] = json!(true);
            values["gateway"]["tokenRateLimit"] = json!({ "requestsPerSecond": 5 });
            values["herald"] = json!({ "reportGatewayAddress": false });
        }
        if lean(target) {
            values["operator"]["resources"]["requests"]["memory"] = json!(LEAN_OPERATOR_MEMORY);
            values["gateway"]["resources"]["requests"]["memory"] = json!(LEAN_ENVOY_MEMORY);
        }
    }

    if let Some(registry) = &config.image_registry {
        values["image"]["registry"] = json!(registry);
    }
    if let Some(tag) = &config.image_tag {
        values["image"]["tag"] = json!(tag);
    }

    values
}

pub(crate) fn helm_args(
    config: &HelmConfig,
    kubeconfig: &std::path::Path,
    values: &std::path::Path,
) -> Vec<String> {
    let invocation = Invocation {
        release: RELEASE,
        chart: &config.chart,
        repo: None,
        version: config.chart_version.as_deref(),
        namespace: NAMESPACE,
    };
    upgrade_args(&invocation, config.timeout, kubeconfig, values)
}

fn upgrade_args(
    invocation: &Invocation<'_>,
    timeout: Duration,
    kubeconfig: &Path,
    values: &Path,
) -> Vec<String> {
    let mut args: Vec<String> = [
        "upgrade",
        "--install",
        invocation.release,
        invocation.chart,
        "--namespace",
        invocation.namespace,
        "--create-namespace",
        "--wait",
        "--atomic",
        "--timeout",
    ]
    .into_iter()
    .map(String::from)
    .collect();

    args.push(format!("{}s", timeout.as_secs()));
    args.push("--kubeconfig".to_string());
    args.push(kubeconfig.to_string_lossy().into_owned());
    args.push("--values".to_string());
    args.push(values.to_string_lossy().into_owned());

    if let Some(repo) = invocation.repo {
        args.push("--repo".to_string());
        args.push(repo.to_string());
    }
    if let Some(version) = invocation.version {
        args.push("--version".to_string());
        args.push(version.to_string());
    }

    args
}

fn redact(outcome: &HelmOutcome, secrets: &[&str]) -> String {
    let line = &outcome.last_line;
    let leaks = secrets.iter().any(|secret| {
        (!secret.is_empty() && line.contains(secret))
            || secret
                .split(|c: char| c.is_whitespace() || c == '"' || c == '\'')
                .any(|part| part.len() >= MIN_REDACTED_PART && line.contains(part))
    });

    if leaks {
        "[output withheld]".to_string()
    } else {
        line.clone()
    }
}

impl<I: HeraldIdentityProvisioner, B: HeraldBindingStore, R: HelmRunner> ClusterBootstrapper
    for HelmBootstrapper<I, B, R>
{
    fn check(&self, target: BootstrapTarget) -> Result<(), CoreError> {
        if let Some(archives) = archives_for(&self.config, target) {
            archives.reachable_from_a_built_cluster()?;
        }
        Ok(())
    }

    async fn bootstrap(&self, request: BootstrapRequest) -> Result<HeraldBinding, CoreError> {
        self.check(request.target)?;
        let minted = self.identities.mint(request.data_plane_id).await?;

        if let Err(error) = self
            .bindings
            .bind(request.data_plane_id, &minted.binding)
            .await
        {
            self.abandon(&request).await;
            return Err(error);
        }

        match self.install(&request, &minted).await {
            Ok(()) => {
                info!(data_plane = %request.data_plane_id.0, "installed the data plane chart");
                Ok(minted.binding.clone())
            }
            Err(error) => {
                self.abandon(&request).await;
                Err(error)
            }
        }
    }
}

impl<I: HeraldIdentityProvisioner, B: HeraldBindingStore, R: HelmRunner> HelmBootstrapper<I, B, R> {
    async fn abandon(&self, request: &BootstrapRequest) {
        let id = request.data_plane_id;
        if let Err(error) = self.bindings.unbind(id).await {
            warn!(data_plane = %id.0, %error, "could not take the binding back after a failed install");
        }
        if let Err(error) = self.identities.revoke(id).await {
            warn!(data_plane = %id.0, %error, "could not revoke the identity after a failed install");
        }
    }
}
