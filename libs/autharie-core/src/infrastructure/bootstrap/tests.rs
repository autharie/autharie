use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use autharie_domain::{
    CoreError,
    dataplane::{
        blueprint::ClusterBlueprint,
        bootstrap::{BootstrapRequest, BootstrapTarget, ClusterBootstrapper},
        cloud_provider::Provider,
        credential::SecretString,
        herald_identity::{HeraldBinding, MintedHeraldIdentity},
        ports::{HeraldBindingStore, HeraldIdentityProvisioner},
        provisioner::ProvisionError,
        value_objects::{DataPlaneId, Region},
    },
    organisation::OrganisationId,
};
use uuid::Uuid;

use super::{ArchiveStore, HelmBootstrapper, HelmConfig, HelmOutcome, HelmRunner, TokioHelmRunner};

const SECRET: &str = "s3cr3t-herald-value";
const KUBECONFIG: &str = "apiVersion: v1\nclusters: token-abcdef123456\n";

struct Identities {
    revoked: Mutex<Vec<DataPlaneId>>,
}

impl Identities {
    fn new() -> Self {
        Self {
            revoked: Mutex::new(Vec::new()),
        }
    }
}

impl HeraldIdentityProvisioner for &Identities {
    async fn mint(&self, dataplane: DataPlaneId) -> Result<MintedHeraldIdentity, CoreError> {
        Ok(MintedHeraldIdentity {
            binding: HeraldBinding {
                client_id: MintedHeraldIdentity::client_id_for(dataplane),
                subject: "subject-1".to_string(),
            },
            secret: SECRET.to_string(),
        })
    }

    async fn revoke(&self, dataplane: DataPlaneId) -> Result<(), CoreError> {
        self.revoked.lock().unwrap().push(dataplane);
        Ok(())
    }
}

struct Bindings {
    bound: Mutex<Vec<(DataPlaneId, HeraldBinding)>>,
    unbound: Mutex<Vec<DataPlaneId>>,
}

impl Bindings {
    fn new() -> Self {
        Self {
            bound: Mutex::new(Vec::new()),
            unbound: Mutex::new(Vec::new()),
        }
    }
}

impl HeraldBindingStore for &Bindings {
    async fn bind(&self, dataplane: DataPlaneId, binding: &HeraldBinding) -> Result<(), CoreError> {
        self.bound
            .lock()
            .unwrap()
            .push((dataplane, binding.clone()));
        Ok(())
    }

    async fn unbind(&self, dataplane: DataPlaneId) -> Result<(), CoreError> {
        self.unbound.lock().unwrap().push(dataplane);
        Ok(())
    }
}

struct Seen {
    args: Vec<String>,
    dir: PathBuf,
    values: Option<String>,
    kubeconfig: String,
    dir_mode: u32,
    values_mode: Option<u32>,
}

struct FakeRunner {
    outcome: HelmOutcome,
    fail_at: Option<usize>,
    seen: Mutex<Vec<Seen>>,
}

impl FakeRunner {
    fn answering(code: i32, last_line: &str) -> Self {
        Self {
            outcome: HelmOutcome {
                code: Some(code),
                last_line: last_line.to_string(),
            },
            fail_at: None,
            seen: Mutex::new(Vec::new()),
        }
    }

    fn failing_call(index: usize, last_line: &str) -> Self {
        Self {
            fail_at: Some(index),
            ..Self::answering(1, last_line)
        }
    }

    fn last(&self) -> Seen {
        self.seen.lock().unwrap().pop().unwrap()
    }
}

impl HelmRunner for &FakeRunner {
    async fn run(&self, args: &[String], working_dir: &Path) -> Result<HelmOutcome, CoreError> {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let values_path = args
            .windows(2)
            .find(|w| w[0] == "--values")
            .map(|w| PathBuf::from(&w[1]));
        let mut seen = self.seen.lock().unwrap();
        let index = seen.len();
        seen.push(Seen {
            args: args.to_vec(),
            dir: working_dir.to_path_buf(),
            values: values_path
                .as_ref()
                .map(|p| std::fs::read_to_string(p).unwrap()),
            kubeconfig: std::fs::read_to_string(working_dir.join("kubeconfig")).unwrap(),
            dir_mode: mode(working_dir),
            values_mode: values_path.as_ref().map(|p| mode(p)),
        });
        if self.fail_at.is_none_or(|at| at == index) {
            Ok(self.outcome.clone())
        } else {
            Ok(HelmOutcome {
                code: Some(0),
                last_line: String::new(),
            })
        }
    }
}

fn request(id: u128) -> BootstrapRequest {
    BootstrapRequest {
        data_plane_id: DataPlaneId(Uuid::from_u128(id)),
        owner: Some(OrganisationId(Uuid::from_u128(9))),
        region: Region::new("fr-par"),
        kubeconfig: SecretString::new(KUBECONFIG),
        target: BootstrapTarget::Platform {
            provider: Provider::Scaleway,
            blueprint: ClusterBlueprint::Starter,
        },
    }
}

fn config() -> HelmConfig {
    HelmConfig::new("https://cp.example", "https://id.example/realms/autharie")
}

fn chart_call(runner: &FakeRunner) -> Seen {
    runner.last()
}

#[tokio::test]
async fn the_secret_is_in_the_values_file_and_not_on_the_command_line() {
    let identities = Identities::new();
    let bindings = Bindings::new();
    let runner = FakeRunner::answering(0, "");
    let bootstrapper = HelmBootstrapper::with_runner(&identities, &bindings, &runner, config());

    bootstrapper.bootstrap(request(1)).await.unwrap();

    let seen = runner.seen.lock().unwrap();
    let values: serde_json::Value =
        serde_json::from_str(seen.last().unwrap().values.as_ref().unwrap()).unwrap();
    assert_eq!(values["controlPlane"]["auth"]["clientSecret"], SECRET);
    let password = values["iggy"]["auth"]["password"].as_str().unwrap();
    assert!(password.len() >= 32);
    assert_ne!(password, "autharie");
    for call in seen.iter() {
        assert_eq!(call.kubeconfig, KUBECONFIG);
        assert!(call.args.iter().all(|a| !a.contains(SECRET)));
        assert!(call.args.iter().all(|a| !a.contains(password)));
        assert!(call.args.iter().all(|a| !a.contains("token-abcdef123456")));
        assert_eq!(call.dir_mode, 0o700);
        assert_eq!(call.values_mode, Some(0o600));
        for flag in ["--atomic", "--wait", "--create-namespace", "--kubeconfig"] {
            assert!(call.args.iter().any(|a| a == flag), "{flag}");
        }
    }
}

#[tokio::test]
async fn each_install_gets_its_own_broker_password() {
    let mut passwords = Vec::new();
    for _ in 0..2 {
        let identities = Identities::new();
        let bindings = Bindings::new();
        let runner = FakeRunner::answering(0, "");
        HelmBootstrapper::with_runner(&identities, &bindings, &runner, config())
            .bootstrap(request(1))
            .await
            .unwrap();
        let values: serde_json::Value =
            serde_json::from_str(chart_call(&runner).values.as_ref().unwrap()).unwrap();
        passwords.push(values["iggy"]["auth"]["password"].to_string());
    }

    assert_ne!(passwords[0], passwords[1]);
}

#[tokio::test]
async fn prerequisites_are_installed_in_order_before_the_chart() {
    let identities = Identities::new();
    let bindings = Bindings::new();
    let runner = FakeRunner::answering(0, "");
    HelmBootstrapper::with_runner(&identities, &bindings, &runner, config())
        .bootstrap(request(1))
        .await
        .unwrap();

    let seen = runner.seen.lock().unwrap();
    let releases: Vec<&str> = seen.iter().map(|s| s.args[2].as_str()).collect();
    assert_eq!(releases, ["cnpg", "keda", "eg", "autharie-dataplane"]);
    for call in seen.iter() {
        assert_eq!(&call.args[..2], ["upgrade", "--install"]);
    }
    let prerequisites = &seen[..3];
    for call in prerequisites {
        assert!(call.args.windows(2).any(|w| w[0] == "--version"
            && !w[1].is_empty()
            && w[1].chars().next().unwrap().is_ascii_alphanumeric()));
    }
    assert!(seen[0].args.windows(2).any(|w| w[0] == "--repo"));
    assert!(seen[2].args.iter().all(|a| a != "--repo"));
    assert!(seen[2].args[3].starts_with("oci://"));
}

#[tokio::test]
async fn a_failing_prerequisite_stops_the_sequence_and_revokes() {
    let identities = Identities::new();
    let bindings = Bindings::new();
    let runner = FakeRunner::failing_call(1, "Error: keda not ready");
    let error = HelmBootstrapper::with_runner(&identities, &bindings, &runner, config())
        .bootstrap(request(1))
        .await
        .unwrap_err();

    let seen = runner.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(!seen[1].dir.exists());
    assert_eq!(
        *identities.revoked.lock().unwrap(),
        vec![DataPlaneId(Uuid::from_u128(1))]
    );
    let message = error.to_string();
    assert!(message.contains("prerequisite keda"), "{message}");
    assert!(message.contains("keda not ready"), "{message}");
}

#[tokio::test]
async fn the_binding_returned_is_the_one_minted_and_the_directory_is_gone() {
    let identities = Identities::new();
    let bindings = Bindings::new();
    let runner = FakeRunner::answering(0, "");
    let bootstrapper = HelmBootstrapper::with_runner(&identities, &bindings, &runner, config());

    let binding = bootstrapper.bootstrap(request(1)).await.unwrap();

    assert_eq!(binding.client_id, format!("herald-{}", Uuid::from_u128(1)));
    assert_eq!(binding.subject, "subject-1");
    assert!(identities.revoked.lock().unwrap().is_empty());
    assert!(!runner.last().dir.exists());
}

#[tokio::test]
async fn a_failed_chart_install_revokes_the_identity_and_removes_the_directory() {
    let identities = Identities::new();
    let bindings = Bindings::new();
    let runner = FakeRunner::failing_call(3, "Error: release failed");
    let bootstrapper = HelmBootstrapper::with_runner(&identities, &bindings, &runner, config());

    let error = bootstrapper.bootstrap(request(1)).await.unwrap_err();

    assert_eq!(
        *identities.revoked.lock().unwrap(),
        vec![DataPlaneId(Uuid::from_u128(1))]
    );
    let message = error.to_string();
    assert!(message.contains("exit 1"), "{message}");
    assert!(message.contains("data plane chart"), "{message}");
    assert!(message.contains("release failed"), "{message}");
    assert!(!runner.last().dir.exists());
}

#[tokio::test]
async fn an_error_never_echoes_a_secret_or_the_kubeconfig() {
    for failing in [0, 3] {
        for echoed in [
            format!("Error: bad value {SECRET}"),
            "Error: token-abcdef123456 rejected".to_string(),
        ] {
            let identities = Identities::new();
            let bindings = Bindings::new();
            let runner = FakeRunner::failing_call(failing, &echoed);
            let bootstrapper =
                HelmBootstrapper::with_runner(&identities, &bindings, &runner, config());

            let message = bootstrapper
                .bootstrap(request(1))
                .await
                .unwrap_err()
                .to_string();

            assert!(!message.contains(SECRET), "{message}");
            assert!(!message.contains("token-abcdef123456"), "{message}");
            assert!(!message.contains(KUBECONFIG), "{message}");
        }
    }
}

#[tokio::test]
async fn an_error_never_echoes_the_generated_password() {
    use std::sync::Arc;

    struct Echo(Mutex<Option<String>>);
    impl HelmRunner for Arc<Echo> {
        async fn run(&self, args: &[String], _: &Path) -> Result<HelmOutcome, CoreError> {
            let values = args.windows(2).find(|w| w[0] == "--values").unwrap();
            let content = std::fs::read_to_string(&values[1]).unwrap();
            let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
            match parsed["iggy"]["auth"]["password"].as_str() {
                Some(password) => {
                    *self.0.lock().unwrap() = Some(password.to_string());
                    Ok(HelmOutcome {
                        code: Some(1),
                        last_line: format!("Error: iggy://u:{password}@host"),
                    })
                }
                None => Ok(HelmOutcome {
                    code: Some(0),
                    last_line: String::new(),
                }),
            }
        }
    }

    let identities = Identities::new();
    let bindings = Bindings::new();
    let echo = Arc::new(Echo(Mutex::new(None)));
    let message = HelmBootstrapper::with_runner(&identities, &bindings, echo.clone(), config())
        .bootstrap(request(1))
        .await
        .unwrap_err()
        .to_string();

    let password = echo.0.lock().unwrap().clone().unwrap();
    assert!(!message.contains(&password), "{message}");
    assert!(message.contains("withheld"), "{message}");
}

#[test]
fn the_version_is_pinned_only_when_configured() {
    let mut pinned = config();
    pinned.chart_version = Some("1.2.3".to_string());
    let with = super::bootstrapper::helm_args(&pinned, Path::new("k"), Path::new("v"));
    let without = super::bootstrapper::helm_args(&config(), Path::new("k"), Path::new("v"));

    assert!(with.windows(2).any(|w| w == ["--version", "1.2.3"]));
    assert!(!without.iter().any(|a| a == "--version"));
}

#[tokio::test]
async fn the_chart_renders_with_exactly_the_values_the_adapter_builds() {
    if std::process::Command::new("helm")
        .arg("version")
        .output()
        .is_err()
    {
        println!("skipped: helm is not on PATH");
        return;
    }

    let id = DataPlaneId(Uuid::from_u128(1));
    let minted = MintedHeraldIdentity {
        binding: HeraldBinding {
            client_id: MintedHeraldIdentity::client_id_for(id),
            subject: "subject-1".to_string(),
        },
        secret: SECRET.to_string(),
    };
    let mut config = config();
    config.image_registry = Some("registry.example".to_string());
    config.image_tag = Some("1.0.0".to_string());

    let workdir = super::workdir::Workdir::create().unwrap();
    let values_file = workdir
        .write_private(
            "values.json",
            super::bootstrapper::values(
                &config,
                id,
                BootstrapTarget::Platform {
                    provider: Provider::Scaleway,
                    blueprint: ClusterBlueprint::Starter,
                },
                &minted,
                "0123456789abcdef0123456789abcdef",
            )
            .to_string()
            .as_bytes(),
        )
        .unwrap();
    let chart = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../charts/autharie-dataplane");
    let args = vec![
        "template".to_string(),
        "autharie-dataplane".to_string(),
        chart.to_string_lossy().into_owned(),
        "--values".to_string(),
        values_file.to_string_lossy().into_owned(),
    ];

    let outcome = TokioHelmRunner::new(PathBuf::from("helm"), Duration::from_secs(30))
        .run(&args, workdir.path())
        .await
        .unwrap();

    assert!(outcome.succeeded(), "{outcome:?}");
}

#[tokio::test]
async fn helm_keeps_its_cache_and_config_inside_the_working_directory() {
    let workdir = std::env::temp_dir().join(format!("helm-home-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&workdir).unwrap();
    let runner = TokioHelmRunner::new(PathBuf::from("sh"), Duration::from_secs(30));

    let mut seen = Vec::new();
    for variable in [
        "HOME",
        "HELM_CACHE_HOME",
        "HELM_CONFIG_HOME",
        "HELM_DATA_HOME",
    ] {
        let args = vec!["-c".to_string(), format!("echo \"${variable}\" >&2")];
        seen.push(runner.run(&args, &workdir).await.unwrap().last_line);
    }

    let root = workdir.to_string_lossy().into_owned();
    std::fs::remove_dir_all(&workdir).unwrap();
    assert_eq!(
        seen,
        vec![
            root.clone(),
            format!("{root}/helm-cache"),
            format!("{root}/helm-config"),
            format!("{root}/helm-data"),
        ]
    );
}

struct BindingWatcher<'a> {
    bindings: &'a Bindings,
    bound_when_helm_first_ran: Mutex<Option<usize>>,
}

impl HelmRunner for &BindingWatcher<'_> {
    async fn run(&self, _: &[String], _: &Path) -> Result<HelmOutcome, CoreError> {
        self.bound_when_helm_first_ran
            .lock()
            .unwrap()
            .get_or_insert(self.bindings.bound.lock().unwrap().len());
        Ok(HelmOutcome {
            code: Some(0),
            last_line: String::new(),
        })
    }
}

#[tokio::test]
async fn the_binding_is_recorded_before_the_first_chart_is_installed() {
    let identities = Identities::new();
    let bindings = Bindings::new();
    let runner = BindingWatcher {
        bindings: &bindings,
        bound_when_helm_first_ran: Mutex::new(None),
    };

    let binding = HelmBootstrapper::with_runner(&identities, &bindings, &runner, config())
        .bootstrap(request(1))
        .await
        .unwrap();

    assert_eq!(*runner.bound_when_helm_first_ran.lock().unwrap(), Some(1));
    assert_eq!(
        *bindings.bound.lock().unwrap(),
        vec![(DataPlaneId(Uuid::from_u128(1)), binding)]
    );
    assert!(bindings.unbound.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_failed_install_takes_the_binding_back_with_the_identity() {
    let identities = Identities::new();
    let bindings = Bindings::new();
    let runner = FakeRunner::failing_call(0, "Error: boom");

    HelmBootstrapper::with_runner(&identities, &bindings, &runner, config())
        .bootstrap(request(1))
        .await
        .unwrap_err();

    let id = DataPlaneId(Uuid::from_u128(1));
    assert_eq!(*bindings.unbound.lock().unwrap(), vec![id]);
    assert_eq!(*identities.revoked.lock().unwrap(), vec![id]);
}

const ARCHIVE_SECRET: &str = "archive-secret-key-0123456789";

fn archives() -> ArchiveStore {
    ArchiveStore {
        endpoint: Some("https://s3.fr-par.scw.cloud".to_string()),
        region: "fr-par".to_string(),
        access_key_id: "SCWARCHIVEKEY".to_string(),
        secret_access_key: SecretString::new(ARCHIVE_SECRET),
    }
}

fn config_with_archives() -> HelmConfig {
    HelmConfig {
        archives: Some(archives()),
        ..config()
    }
}

fn request_for(target: BootstrapTarget) -> BootstrapRequest {
    BootstrapRequest {
        target,
        ..request(1)
    }
}

async fn chart_values(config: HelmConfig, target: BootstrapTarget) -> serde_json::Value {
    let identities = Identities::new();
    let bindings = Bindings::new();
    let runner = FakeRunner::answering(0, "");
    HelmBootstrapper::with_runner(&identities, &bindings, &runner, config)
        .bootstrap(request_for(target))
        .await
        .unwrap();
    serde_json::from_str(chart_call(&runner).values.as_ref().unwrap()).unwrap()
}

/// @spec-dparch-1
#[tokio::test]
async fn a_platform_build_gets_the_object_store_and_its_credentials() {
    let values = chart_values(
        config_with_archives(),
        BootstrapTarget::Platform {
            provider: Provider::Scaleway,
            blueprint: ClusterBlueprint::Starter,
        },
    )
    .await;

    let store = &values["objectStore"];
    assert_eq!(store["enabled"], true);
    assert_eq!(store["endpoint"], "https://s3.fr-par.scw.cloud");
    assert_eq!(store["region"], "fr-par");
    assert_eq!(store["credentials"]["accessKeyId"], "SCWARCHIVEKEY");
    assert_eq!(store["credentials"]["secretAccessKey"], ARCHIVE_SECRET);
}

async fn prerequisite_and_chart_values(
    target: BootstrapTarget,
    release: &str,
) -> (serde_json::Value, serde_json::Value) {
    let identities = Identities::new();
    let bindings = Bindings::new();
    let runner = FakeRunner::answering(0, "");
    HelmBootstrapper::with_runner(&identities, &bindings, &runner, config())
        .bootstrap(request_for(target))
        .await
        .unwrap();
    let seen = runner.seen.lock().unwrap();
    let found = seen
        .iter()
        .find(|call| call.args[2] == release)
        .expect("the prerequisite is installed");
    let parse = |call: &Seen| serde_json::from_str(call.values.as_ref().unwrap()).unwrap();
    (parse(found), parse(seen.last().unwrap()))
}

async fn keda_and_chart_values(target: BootstrapTarget) -> (serde_json::Value, serde_json::Value) {
    prerequisite_and_chart_values(target, "keda").await
}

/// @spec-ovhdev-7
#[tokio::test]
async fn a_dev_build_on_ovh_asks_for_less_cpu_than_on_kapsule() {
    let (keda, chart) = keda_and_chart_values(BootstrapTarget::Platform {
        provider: Provider::Ovh,
        blueprint: ClusterBlueprint::Dev,
    })
    .await;
    for pod in ["operator", "metricServer", "webhooks"] {
        assert_eq!(keda["resources"][pod]["requests"]["cpu"], "25m", "{keda}");
    }
    assert_eq!(
        chart["operator"]["ferriskeyApiResources"]["requests"]["cpu"],
        "200m"
    );

    let (keda, chart) = keda_and_chart_values(BootstrapTarget::Platform {
        provider: Provider::Scaleway,
        blueprint: ClusterBlueprint::Dev,
    })
    .await;
    assert_eq!(keda, serde_json::json!({}));
    assert_eq!(
        chart["operator"]["ferriskeyApiResources"]["requests"]["cpu"],
        "500m"
    );
}

/// @spec-devoff-7
#[tokio::test]
async fn a_dev_build_gets_a_cluster_ip_gateway_on_host_ports_and_no_reported_address() {
    let values = chart_values(
        config(),
        BootstrapTarget::Platform {
            provider: Provider::Scaleway,
            blueprint: ClusterBlueprint::Dev,
        },
    )
    .await;

    assert_eq!(values["gateway"]["service"]["type"], "ClusterIP");
    assert_eq!(values["gateway"]["hostPorts"], true);
    assert_eq!(values["herald"]["reportGatewayAddress"], false);
}

/// @spec-devoff-10
#[tokio::test]
async fn every_platform_build_serves_https_with_the_managed_platform_certificate() {
    for blueprint in [
        ClusterBlueprint::Starter,
        ClusterBlueprint::Launch,
        ClusterBlueprint::Dev,
    ] {
        let values = chart_values(
            config(),
            BootstrapTarget::Platform {
                provider: Provider::Scaleway,
                blueprint,
            },
        )
        .await;

        assert_eq!(
            values["gateway"]["tls"]["secretName"],
            "autharie-wildcard-tls"
        );
        assert_eq!(values["gateway"]["tls"]["managed"], true);
    }
}

/// @spec-devoff-10
#[tokio::test]
async fn a_customer_cloud_build_gets_no_platform_certificate() {
    let values = chart_values(config(), BootstrapTarget::Customer).await;

    assert!(values.get("gateway").is_none(), "{values}");
}

/// @spec-devoff-9
#[tokio::test]
async fn a_dev_build_has_no_shared_database() {
    let values = chart_values(
        config(),
        BootstrapTarget::Platform {
            provider: Provider::Scaleway,
            blueprint: ClusterBlueprint::Dev,
        },
    )
    .await;

    assert_eq!(values["sharedDatabase"]["enabled"], false);
}

/// @spec-devoff-12
#[tokio::test]
async fn a_dev_build_runs_the_mcp_gateway() {
    let values = chart_values(
        config(),
        BootstrapTarget::Platform {
            provider: Provider::Scaleway,
            blueprint: ClusterBlueprint::Dev,
        },
    )
    .await;

    assert_eq!(values["agents"]["enabled"], true);
}

/// @spec-devoff-14
#[tokio::test]
async fn a_dev_build_rate_limits_the_token_endpoint() {
    let values = chart_values(
        config(),
        BootstrapTarget::Platform {
            provider: Provider::Scaleway,
            blueprint: ClusterBlueprint::Dev,
        },
    )
    .await;

    assert_eq!(values["gateway"]["tokenRateLimit"]["requestsPerSecond"], 5);
}

/// @spec-devoff-13
#[tokio::test]
async fn a_dev_build_gives_the_ferriskey_api_requests() {
    let values = chart_values(
        config(),
        BootstrapTarget::Platform {
            provider: Provider::Scaleway,
            blueprint: ClusterBlueprint::Dev,
        },
    )
    .await;

    assert_eq!(
        values["operator"]["ferriskeyApiResources"]["requests"],
        serde_json::json!({ "cpu": "500m", "memory": "128Mi" })
    );
}

/// @spec-devoff-7
#[tokio::test]
async fn no_other_build_gets_the_dev_gateway_values() {
    for target in [
        BootstrapTarget::Platform {
            provider: Provider::Scaleway,
            blueprint: ClusterBlueprint::Starter,
        },
        BootstrapTarget::Platform {
            provider: Provider::Ovh,
            blueprint: ClusterBlueprint::Starter,
        },
        BootstrapTarget::Platform {
            provider: Provider::Scaleway,
            blueprint: ClusterBlueprint::Launch,
        },
        BootstrapTarget::Customer,
    ] {
        let values = chart_values(config(), target).await;

        assert!(values["gateway"].get("service").is_none(), "{values}");
        assert!(values["gateway"].get("hostPorts").is_none(), "{values}");
        assert!(
            values["gateway"].get("tokenRateLimit").is_none(),
            "{values}"
        );
        assert!(values.get("herald").is_none(), "{values}");
    }
}

/// @spec-devoff-9 @spec-devoff-12 @spec-devoff-13
#[tokio::test]
async fn a_launch_or_customer_build_keeps_the_shared_database_and_no_agents() {
    for target in [
        BootstrapTarget::Platform {
            provider: Provider::Scaleway,
            blueprint: ClusterBlueprint::Launch,
        },
        BootstrapTarget::Customer,
    ] {
        let values = chart_values(config(), target).await;

        assert!(values.get("sharedDatabase").is_none(), "{values}");
        assert!(values.get("agents").is_none(), "{values}");
        assert!(values.get("operator").is_none(), "{values}");
    }
}

/// @spec-ovhstarter-10
#[tokio::test]
async fn a_starter_build_runs_agents_without_the_shared_database_and_with_api_requests() {
    for provider in [Provider::Scaleway, Provider::Ovh] {
        let values = chart_values(
            config(),
            BootstrapTarget::Platform {
                provider,
                blueprint: ClusterBlueprint::Starter,
            },
        )
        .await;

        assert_eq!(values["agents"]["enabled"], true, "{values}");
        assert_eq!(values["sharedDatabase"]["enabled"], false, "{values}");
        assert_eq!(
            values["operator"]["ferriskeyApiResources"]["requests"],
            serde_json::json!({ "cpu": "500m", "memory": "512Mi" })
        );
    }
}

/// @spec-ovhstarter-10
#[tokio::test]
async fn only_a_starter_build_on_ovh_gets_the_lean_requests() {
    let (keda, chart) = keda_and_chart_values(BootstrapTarget::Platform {
        provider: Provider::Ovh,
        blueprint: ClusterBlueprint::Starter,
    })
    .await;
    assert_eq!(keda["resources"]["operator"]["requests"]["memory"], "64Mi");
    assert_eq!(chart["operator"]["resources"]["requests"]["memory"], "64Mi");
    assert_eq!(chart["gateway"]["resources"]["requests"]["memory"], "64Mi");

    let (keda, chart) = keda_and_chart_values(BootstrapTarget::Platform {
        provider: Provider::Scaleway,
        blueprint: ClusterBlueprint::Starter,
    })
    .await;
    assert_eq!(keda, serde_json::json!({}));
    assert!(chart["operator"].get("resources").is_none(), "{chart}");
    assert!(chart["gateway"].get("resources").is_none(), "{chart}");
}

/// @spec-dparch-2
#[tokio::test]
async fn a_customer_cloud_build_never_gets_the_object_store() {
    let values = chart_values(config_with_archives(), BootstrapTarget::Customer).await;

    assert!(values.get("objectStore").is_none(), "{values}");
    assert!(!values.to_string().contains(ARCHIVE_SECRET));
}

/// @spec-dparch-3
#[tokio::test]
async fn no_build_gets_an_object_store_when_archiving_is_disabled() {
    for target in [
        BootstrapTarget::Platform {
            provider: Provider::Scaleway,
            blueprint: ClusterBlueprint::Starter,
        },
        BootstrapTarget::Customer,
    ] {
        let values = chart_values(config(), target).await;

        assert!(values.get("objectStore").is_none(), "{values}");
    }
}

fn config_archiving_to(endpoint: Option<&str>) -> HelmConfig {
    HelmConfig {
        archives: Some(ArchiveStore {
            endpoint: endpoint.map(str::to_string),
            ..archives()
        }),
        ..config()
    }
}

const DEV: BootstrapTarget = BootstrapTarget::Platform {
    provider: Provider::Ovh,
    blueprint: ClusterBlueprint::Dev,
};

/// @spec-dparch-6
#[tokio::test]
async fn a_platform_build_is_refused_when_its_cluster_cannot_reach_the_archives() {
    for endpoint in [
        Some("http://autharie-rustfs.autharie.svc.cluster.local:9000"),
        Some("http://autharie-rustfs.autharie.svc.cluster.local.:9000"),
        Some("http://autharie-rustfs.autharie.svc:9000"),
        Some("https://AUTHARIE-RUSTFS.autharie.SVC"),
        Some("http://rustfs:9000"),
        Some("http://localhost:9800"),
        Some("http://127.0.0.1:9800"),
        Some("http://[::1]:9800"),
        Some("http://0.0.0.0:9800"),
        Some("rustfs:9000"),
        Some("s3.fr-par.scw.cloud"),
        Some("  "),
        Some(""),
        None,
    ] {
        let identities = Identities::new();
        let bindings = Bindings::new();
        let runner = FakeRunner::answering(0, "");
        let bootstrapper = HelmBootstrapper::with_runner(
            &identities,
            &bindings,
            &runner,
            config_archiving_to(endpoint),
        );

        for refused in [
            bootstrapper.check(DEV),
            bootstrapper.bootstrap(request_for(DEV)).await.map(|_| ()),
        ] {
            assert!(
                matches!(
                    refused,
                    Err(CoreError::Provision(ProvisionError::ArchivesUnreachable(_)))
                ),
                "{endpoint:?}: {refused:?}"
            );
        }
        assert!(runner.seen.lock().unwrap().is_empty(), "{endpoint:?}");
        assert!(bindings.bound.lock().unwrap().is_empty(), "{endpoint:?}");
    }
}

/// @spec-dparch-6
#[test]
fn a_build_that_can_reach_its_archives_or_has_none_is_accepted() {
    let identities = Identities::new();
    let bindings = Bindings::new();
    let runner = FakeRunner::answering(0, "");
    let internal = Some("http://autharie-rustfs.autharie.svc.cluster.local:9000");

    for (config, target) in [
        (
            config_archiving_to(Some("https://s3.fr-par.scw.cloud")),
            DEV,
        ),
        (
            config_archiving_to(Some("https://s3.rbx.io.cloud.ovh.net")),
            DEV,
        ),
        (
            config_archiving_to(Some("https://svc.example.com:9000")),
            DEV,
        ),
        (config_archiving_to(Some("http://203.0.113.7:9000")), DEV),
        (config(), DEV),
        (config_archiving_to(internal), BootstrapTarget::Customer),
    ] {
        let endpoint = config.archives.as_ref().and_then(|a| a.endpoint.clone());
        let accepted =
            HelmBootstrapper::with_runner(&identities, &bindings, &runner, config).check(target);

        assert!(accepted.is_ok(), "{endpoint:?}: {accepted:?}");
    }
}

/// @spec-dparch-5
#[tokio::test]
async fn an_error_never_echoes_the_archive_secret() {
    for failing in [0, 3] {
        for echoed in [
            format!("Error: bad value {ARCHIVE_SECRET}"),
            format!("Error: secretAccessKey: \"{ARCHIVE_SECRET}\" rejected"),
        ] {
            let identities = Identities::new();
            let bindings = Bindings::new();
            let runner = FakeRunner::failing_call(failing, &echoed);

            let message = HelmBootstrapper::with_runner(
                &identities,
                &bindings,
                &runner,
                config_with_archives(),
            )
            .bootstrap(request_for(BootstrapTarget::Platform {
                provider: Provider::Scaleway,
                blueprint: ClusterBlueprint::Starter,
            }))
            .await
            .unwrap_err()
            .to_string();

            assert!(!message.contains(ARCHIVE_SECRET), "{message}");
            assert!(message.contains("withheld"), "{message}");
        }
    }
}

/// @spec-dparch-5
#[test]
fn the_debug_output_of_the_configuration_hides_the_archive_secret() {
    let rendered = format!("{:?}", config_with_archives());

    assert!(!rendered.contains(ARCHIVE_SECRET), "{rendered}");
    assert!(!rendered.contains("SCWARCHIVEKEY"), "{rendered}");
}

#[test]
fn the_object_store_values_render_the_secret_in_the_chart() {
    if std::process::Command::new("helm")
        .arg("version")
        .output()
        .is_err()
    {
        println!("skipped: helm is not on PATH");
        return;
    }
    let id = DataPlaneId(Uuid::from_u128(1));
    let minted = MintedHeraldIdentity {
        binding: HeraldBinding {
            client_id: MintedHeraldIdentity::client_id_for(id),
            subject: "subject-1".to_string(),
        },
        secret: SECRET.to_string(),
    };
    let workdir = super::workdir::Workdir::create().unwrap();
    let values_file = workdir
        .write_private(
            "values.json",
            super::bootstrapper::values(
                &config_with_archives(),
                id,
                BootstrapTarget::Platform {
                    provider: Provider::Scaleway,
                    blueprint: ClusterBlueprint::Starter,
                },
                &minted,
                "0123456789abcdef0123456789abcdef",
            )
            .to_string()
            .as_bytes(),
        )
        .unwrap();
    let chart = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../charts/autharie-dataplane");

    let output = std::process::Command::new("helm")
        .arg("template")
        .arg("autharie-dataplane")
        .arg(chart)
        .arg("--values")
        .arg(&values_file)
        .output()
        .unwrap();

    let rendered = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    assert!(rendered.contains("ACCESS_SECRET_KEY: \"archive-secret-key-0123456789\""));
}

/// @spec-devoff-8
#[test]
fn the_dev_values_render_host_ports_and_a_herald_without_gateway_variables() {
    if std::process::Command::new("helm")
        .arg("version")
        .output()
        .is_err()
    {
        println!("skipped: helm is not on PATH");
        return;
    }
    let id = DataPlaneId(Uuid::from_u128(1));
    let minted = MintedHeraldIdentity {
        binding: HeraldBinding {
            client_id: MintedHeraldIdentity::client_id_for(id),
            subject: "subject-1".to_string(),
        },
        secret: SECRET.to_string(),
    };
    let render = |target| {
        let workdir = super::workdir::Workdir::create().unwrap();
        let values_file = workdir
            .write_private(
                "values.json",
                super::bootstrapper::values(
                    &config(),
                    id,
                    target,
                    &minted,
                    "0123456789abcdef0123456789abcdef",
                )
                .to_string()
                .as_bytes(),
            )
            .unwrap();
        let chart = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../charts/autharie-dataplane");
        let output = std::process::Command::new("helm")
            .arg("template")
            .arg("autharie-dataplane")
            .arg(chart)
            .arg("--values")
            .arg(&values_file)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };

    let dev = render(BootstrapTarget::Platform {
        provider: Provider::Scaleway,
        blueprint: ClusterBlueprint::Dev,
    });
    assert!(dev.contains("hostPort: 80"), "{dev}");
    assert!(dev.contains("hostPort: 443"), "{dev}");
    assert!(dev.contains("maxSurge: 0"), "{dev}");
    assert!(dev.contains("type: ClusterIP"), "{dev}");
    assert_eq!(dev.matches("AUTHARIE_GATEWAY_NAME\n").count(), 1);

    let starter = render(BootstrapTarget::Platform {
        provider: Provider::Scaleway,
        blueprint: ClusterBlueprint::Starter,
    });
    assert!(!starter.contains("hostPort"), "{starter}");
    assert_eq!(starter.matches("AUTHARIE_GATEWAY_NAME\n").count(), 2);

    // @spec-devoff-11: Herald still learns where to write the managed
    // certificate on a cluster that does not report its address.
    for render in [&dev, &starter] {
        assert!(render.contains("GATEWAY_TLS_SECRET_NAME"), "{render}");
    }
    assert_eq!(
        dev.matches("AUTHARIE_GATEWAY_NAMESPACE\n").count(),
        starter.matches("AUTHARIE_GATEWAY_NAMESPACE\n").count(),
    );
    let launch = render(BootstrapTarget::Platform {
        provider: Provider::Scaleway,
        blueprint: ClusterBlueprint::Launch,
    });

    // @spec-devoff-12 @spec-ovhstarter-10: Dev and Starter clusters run the MCP
    // gateway and the FerrisKey MCP server, and Herald knows where the gateway
    // runs.
    for name in [
        "name: mcp-gateway\n",
        "MCP_GATEWAY_NAMESPACE",
        "autharie-ferriskey-mcp:",
    ] {
        assert!(dev.contains(name), "{name} missing from {dev}");
        assert!(starter.contains(name), "{name} missing from {starter}");
        assert!(!launch.contains(name), "{name} in {launch}");
    }

    // @spec-devoff-13 @spec-ovhstarter-10
    let api_resources = r#"value: "{\"requests\":{\"cpu\":\"500m\",\"memory\":\"128Mi\"}}""#;
    assert!(dev.contains(api_resources), "{dev}");
    let starter_resources = r#"value: "{\"requests\":{\"cpu\":\"500m\",\"memory\":\"512Mi\"}}""#;
    assert!(starter.contains(starter_resources), "{starter}");
    assert!(
        !launch.contains("AUTHARIE_FERRISKEY_API_RESOURCES"),
        "{launch}"
    );

    // @spec-devoff-14
    assert!(dev.contains("kind: BackendTrafficPolicy"), "{dev}");
    assert!(dev.contains("/protocol/openid-connect/token\""), "{dev}");
    assert_eq!(dev.matches("requests: 5\n").count(), 2, "{dev}");
    assert!(!starter.contains("BackendTrafficPolicy"), "{starter}");
}

/// @spec-ovhdev-7
#[tokio::test]
async fn a_dev_build_on_ovh_asks_for_less_memory_than_on_kapsule() {
    let ovh = BootstrapTarget::Platform {
        provider: Provider::Ovh,
        blueprint: ClusterBlueprint::Dev,
    };
    let kapsule = BootstrapTarget::Platform {
        provider: Provider::Scaleway,
        blueprint: ClusterBlueprint::Dev,
    };

    let (keda, chart) = keda_and_chart_values(ovh).await;
    let (eg, _) = prerequisite_and_chart_values(ovh, "eg").await;

    for (pod, memory) in [
        ("operator", "64Mi"),
        ("metricServer", "48Mi"),
        ("webhooks", "32Mi"),
    ] {
        assert_eq!(
            keda["resources"][pod]["requests"]["memory"], memory,
            "{keda}"
        );
    }
    assert_eq!(
        eg["deployment"]["envoyGateway"]["resources"]["requests"],
        serde_json::json!({ "cpu": "25m", "memory": "96Mi" })
    );
    assert_eq!(chart["operator"]["resources"]["requests"]["memory"], "64Mi");
    assert_eq!(chart["gateway"]["resources"]["requests"]["memory"], "64Mi");
    assert_eq!(chart["gateway"]["service"]["type"], "ClusterIP");

    let (eg, chart) = prerequisite_and_chart_values(kapsule, "eg").await;
    assert_eq!(eg, serde_json::json!({}));
    assert!(chart["operator"].get("resources").is_none(), "{chart}");
    assert!(chart["gateway"].get("resources").is_none(), "{chart}");
}
