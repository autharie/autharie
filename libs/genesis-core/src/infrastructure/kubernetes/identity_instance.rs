use std::collections::{BTreeMap, BTreeSet};

use autharie_crds::common::types::{ResourceList, ResourceRequirements};
use autharie_crds::v1alpha::identity_instance::{
    BackupConfig, DatabaseConfig, DatabaseMode, FerriskeyConfig, IdentityInstance,
    IdentityInstanceSpec, IdentityProvider, ManagedClusterConfig, ManagedClusterStorage,
    RestoreConfig,
};
use autharie_crds::v1alpha::identity_instance_backup::{
    IdentityInstanceBackup, IdentityInstanceBackupSchedule, IdentityInstanceBackupScheduleSpec,
    IdentityInstanceBackupSpec,
};
use autharie_crds::v1alpha::identity_instance_upgrade::IdentityInstanceRef as CrdIdentityInstanceRef;
use chrono::Utc;
use k8s_openapi::api::core::v1::{Namespace, Secret};
use k8s_openapi::api::networking::v1::{
    NetworkPolicy, NetworkPolicyIngressRule, NetworkPolicyPeer, NetworkPolicySpec,
};
use k8s_openapi::api::rbac::v1::{RoleBinding, RoleRef, Subject};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{LabelSelector, OwnerReference};
use kube::api::{DeleteParams, ListParams, Patch, PatchParams};
use kube::core::ObjectMeta;
use kube::{Api, Client, Resource};
use tracing::{error, info};

use crate::domain::entities::deployment_payload::DatabasePlacement;
use crate::domain::entities::dump_restore::DumpRestoreRequest;
use crate::domain::entities::iam_settings_payload::Branding;
use crate::domain::entities::identity_instance::{
    DesiredArchive, DesiredIdentityInstance, IdentityInstanceProvider, IdentityInstanceRef, Removal,
};
use crate::domain::error::GenesisError;
use crate::domain::ports::{BoxFuture, IdentityInstancePort};
use crate::infrastructure::kubernetes::vacated_namespaces;

/// The field manager genesis identifies itself as when server-side-applying resources.
/// Using a stable manager name (rather than a blind create) is what makes redelivering
/// the same `deployment.*` event safe: the second apply simply re-asserts the same
/// fields instead of conflicting with a prior create.
pub(super) const FIELD_MANAGER: &str = "genesis";

pub(super) const MANAGED_BY_LABEL: &str = "app.kubernetes.io/managed-by";

const NAMESPACE_NAME_LABEL: &str = "kubernetes.io/metadata.name";

const TENANT_POLICY: &str = "autharie-tenant-isolation";

const COMPONENT_LABEL: &str = "app.kubernetes.io/component";

const OPERATOR_SECRETS_COMPONENT: &str = "operator-secrets";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum TenantIsolation {
    #[default]
    Off,
    Ingress {
        admitted: Vec<String>,
    },
}

impl TenantIsolation {
    pub fn admitting<N: AsRef<str>>(namespaces: impl IntoIterator<Item = N>) -> Self {
        let admitted: Vec<String> = namespaces
            .into_iter()
            .map(|namespace| namespace.as_ref().trim().to_string())
            .filter(|namespace| !namespace.is_empty())
            .collect();

        if admitted.is_empty() {
            return Self::Off;
        }

        Self::Ingress { admitted }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum OperatorAccess {
    #[default]
    Off,
    Bound {
        role: String,
        service_account: String,
        namespace: String,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OperatorBindings {
    pub bound: usize,
    pub failed: usize,
}

impl OperatorAccess {
    pub fn binding(role: &str, service_account: &str, namespace: &str) -> Self {
        let (role, service_account, namespace) =
            (role.trim(), service_account.trim(), namespace.trim());

        if role.is_empty() || service_account.is_empty() || namespace.is_empty() {
            return Self::Off;
        }

        Self::Bound {
            role: role.to_string(),
            service_account: service_account.to_string(),
            namespace: namespace.to_string(),
        }
    }
}

/// The secret CloudNativePG reads the object store credentials from, in the
/// instance's own namespace.
///
/// A fixed name rather than a configured one. Both ends of it are written by
/// this platform -- genesis names it here, the operator fills it -- and a name
/// that can differ between them is a name that eventually does.
const ARCHIVE_CREDENTIALS_SECRET: &str = "autharie-object-store";

/// Where the object store answers, from inside this data plane.
///
/// Read here rather than sent by the control plane: the two sides can be on
/// different networks, and the endpoint that works from one is not always the
/// one that works from the other. Absent means AWS, which is the only store
/// that needs no endpoint.
fn store_endpoint() -> Option<String> {
    std::env::var("OBJECT_STORE_ENDPOINT")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub struct KubeIdentityInstancePort {
    client: Client,
    isolation: TenantIsolation,
    operator_access: OperatorAccess,
}

impl KubeIdentityInstancePort {
    pub fn new(
        client: Client,
        isolation: TenantIsolation,
        operator_access: OperatorAccess,
    ) -> Self {
        Self {
            client,
            isolation,
            operator_access,
        }
    }

    /// Builds a client from the ambient Kubernetes configuration (in-cluster config
    /// when running as a pod, or the local kubeconfig otherwise).
    pub async fn from_env(
        isolation: TenantIsolation,
        operator_access: OperatorAccess,
    ) -> Result<Self, GenesisError> {
        let client = Client::try_default()
            .await
            .map_err(|error| GenesisError::Kubernetes {
                message: format!("failed to build Kubernetes client: {error}"),
            })?;

        Ok(Self::new(client, isolation, operator_access))
    }
}

/// The recurring archive to schedule for an instance, if it gets one.
///
/// None for a shared database, even with a destination: there the
/// destination is where the operator's daily dump goes, and a schedule would
/// make the operator create a CloudNativePG ScheduledBackup for a cluster the
/// instance does not have.
fn scheduled_archive(desired: &DesiredIdentityInstance) -> Option<&DesiredArchive> {
    match desired.placement {
        DatabasePlacement::Managed => desired.archive.as_ref(),
        DatabasePlacement::Shared => None,
    }
}

impl KubeIdentityInstancePort {
    /// Applies the recurring archive beside the instance it belongs to.
    ///
    /// One schedule per instance, named after it: two would be two answers to
    /// "when is this backed up", and a generated name would leave the previous
    /// one behind on every apply.
    async fn apply_archive_schedule(
        &self,
        reference: &IdentityInstanceRef,
        archive: &DesiredArchive,
        owner: Option<OwnerReference>,
    ) -> Result<(), GenesisError> {
        let api: Api<IdentityInstanceBackupSchedule> =
            Api::namespaced(self.client.clone(), &reference.namespace);

        info!(
            name = %reference.name,
            namespace = %reference.namespace,
            "applying IdentityInstanceBackupSchedule"
        );

        let resource = to_archive_schedule(reference, archive, owner);

        api.patch(
            &reference.name,
            &PatchParams::apply(FIELD_MANAGER).force(),
            &Patch::Apply(&resource),
        )
        .await
        .map_err(|error| GenesisError::Kubernetes {
            message: error.to_string(),
        })?;

        Ok(())
    }

    /// Creates the namespace the deployment lives in, if it is not there.
    ///
    /// Nobody else does. The control plane derives a namespace name from the
    /// environment and the deployment name and sends it in the payload; the
    /// operator reconciles resources *inside* it; and Kubernetes will not
    /// create one implicitly. So without this the apply below fails with
    /// `namespaces "..." not found` -- forever, for every deployment.
    ///
    /// Server-side apply rather than create-and-ignore-409: the same event can
    /// be redelivered, and an apply that re-asserts the same fields is the
    /// whole reason this adapter uses a stable field manager.
    async fn ensure_namespace(&self, namespace: &str) -> Result<(), GenesisError> {
        let api: Api<Namespace> = Api::all(self.client.clone());
        let params = PatchParams::apply(FIELD_MANAGER).force();

        let existing = api
            .get_opt(namespace)
            .await
            .map_err(|error| GenesisError::Kubernetes {
                message: format!("failed to read namespace {namespace}: {error}"),
            })?;

        admit(namespace, existing.as_ref())?;

        let resource = Namespace {
            metadata: ObjectMeta {
                name: Some(namespace.to_string()),
                // So an operator can tell which namespaces on a data plane are
                // Autharie's, and a cleanup can find them without guessing at
                // the naming convention.
                labels: Some(BTreeMap::from([(
                    MANAGED_BY_LABEL.to_string(),
                    FIELD_MANAGER.to_string(),
                )])),
                ..Default::default()
            },
            ..Default::default()
        };

        info!(namespace = %namespace, "ensuring namespace");

        api.patch(namespace, &params, &Patch::Apply(&resource))
            .await
            .map_err(|error| GenesisError::Kubernetes {
                message: format!("failed to ensure namespace {namespace}: {error}"),
            })?;

        if let TenantIsolation::Ingress { admitted } = &self.isolation {
            let policies: Api<NetworkPolicy> = Api::namespaced(self.client.clone(), namespace);

            info!(namespace = %namespace, "ensuring tenant network policy");

            policies
                .patch(
                    TENANT_POLICY,
                    &params,
                    &Patch::Apply(&to_tenant_policy(namespace, admitted)),
                )
                .await
                .map_err(|error| GenesisError::Kubernetes {
                    message: format!("failed to isolate namespace {namespace}: {error}"),
                })?;
        }

        self.bind_operator(namespace).await?;

        Ok(())
    }

    async fn bind_operator(&self, namespace: &str) -> Result<(), GenesisError> {
        let OperatorAccess::Bound {
            role,
            service_account,
            namespace: operator_namespace,
        } = &self.operator_access
        else {
            return Ok(());
        };

        let bindings: Api<RoleBinding> = Api::namespaced(self.client.clone(), namespace);

        info!(namespace = %namespace, "ensuring the operator's access to secrets");

        bindings
            .patch(
                role,
                &PatchParams::apply(FIELD_MANAGER).force(),
                &Patch::Apply(&to_operator_binding(
                    namespace,
                    role,
                    service_account,
                    operator_namespace,
                )),
            )
            .await
            .map_err(|error| GenesisError::Kubernetes {
                message: format!("failed to bind the operator in namespace {namespace}: {error}"),
            })?;

        Ok(())
    }

    pub async fn bind_operator_where_instances_live(
        &self,
    ) -> Result<OperatorBindings, GenesisError> {
        if self.operator_access == OperatorAccess::Off {
            return Ok(OperatorBindings::default());
        }

        let instances: Api<IdentityInstance> = Api::all(self.client.clone());
        let listed = instances
            .list(&ListParams::default())
            .await
            .map_err(|error| GenesisError::Kubernetes {
                message: format!("failed to list identity instances: {error}"),
            })?;

        let namespaces: BTreeSet<String> = listed
            .items
            .into_iter()
            .filter_map(|instance| instance.metadata.namespace)
            .collect();

        let mut bindings = OperatorBindings::default();
        for namespace in &namespaces {
            match self.bind_operator(namespace).await {
                Ok(()) => bindings.bound += 1,
                Err(failure) => {
                    error!(namespace = %namespace, error = %failure, "the operator was not bound in a namespace that holds instances");
                    bindings.failed += 1;
                }
            }
        }

        Ok(bindings)
    }
}

impl IdentityInstancePort for KubeIdentityInstancePort {
    fn apply<'a>(
        &'a self,
        desired: &'a DesiredIdentityInstance,
    ) -> BoxFuture<'a, Result<(), GenesisError>> {
        Box::pin(async move {
            self.ensure_namespace(&desired.reference.namespace).await?;

            let api: Api<IdentityInstance> =
                Api::namespaced(self.client.clone(), &desired.reference.namespace);

            let resource = to_identity_instance(desired);
            let params = PatchParams::apply(FIELD_MANAGER).force();

            info!(
                name = %desired.reference.name,
                namespace = %desired.reference.namespace,
                "applying IdentityInstance"
            );

            let applied = api
                .patch(&desired.reference.name, &params, &Patch::Apply(&resource))
                .await
                .map_err(|error| GenesisError::Kubernetes {
                    message: error.to_string(),
                })?;

            // After the instance, never before: a schedule referring to an
            // instance that is not there yet reconciles into an error the
            // operator retries until the instance appears, and the noise makes
            // a real failure hard to find.
            if let Some(archive) = scheduled_archive(desired) {
                self.apply_archive_schedule(
                    &desired.reference,
                    archive,
                    applied.controller_owner_ref(&()),
                )
                .await?;
            }

            Ok(())
        })
    }

    fn delete<'a>(
        &'a self,
        reference: &'a IdentityInstanceRef,
    ) -> BoxFuture<'a, Result<Removal, GenesisError>> {
        Box::pin(async move {
            let api: Api<IdentityInstance> =
                Api::namespaced(self.client.clone(), &reference.namespace);

            info!(
                name = %reference.name,
                namespace = %reference.namespace,
                "deleting IdentityInstance"
            );

            vacated_namespaces::mark(&self.client, &reference.namespace, Utc::now()).await?;

            match api.delete(&reference.name, &DeleteParams::default()).await {
                // The object itself comes back while a finalizer holds it.
                Ok(answer) if answer.is_left() => Ok(Removal::UnderWay),
                Ok(_) => Ok(Removal::Gone),
                Err(error) if is_not_found(&error) => Ok(Removal::Gone),
                Err(error) => Err(GenesisError::Kubernetes {
                    message: error.to_string(),
                }),
            }
        })
    }

    fn set_allowed_cidrs<'a>(
        &'a self,
        reference: &'a IdentityInstanceRef,
        ranges: Option<Vec<String>>,
    ) -> BoxFuture<'a, Result<(), GenesisError>> {
        Box::pin(async move {
            let api: Api<IdentityInstance> =
                Api::namespaced(self.client.clone(), &reference.namespace);

            info!(
                name = %reference.name,
                namespace = %reference.namespace,
                "setting the allow list"
            );

            // A merge patch writes null as "remove this field", which is what
            // going back to open has to mean. A server-side apply of the same
            // shape would leave the previous list in place, because an apply
            // does not remove what it does not mention.
            let patch = serde_json::json!({
                "spec": { "allowedCidrs": ranges }
            });

            api.patch(
                &reference.name,
                &kube::api::PatchParams::default(),
                &kube::api::Patch::Merge(&patch),
            )
            .await
            .map_err(|error| GenesisError::Kubernetes {
                message: error.to_string(),
            })?;

            Ok(())
        })
    }

    fn set_iam<'a>(
        &'a self,
        reference: &'a IdentityInstanceRef,
        branding: Option<Branding>,
    ) -> BoxFuture<'a, Result<(), GenesisError>> {
        Box::pin(async move {
            let api: Api<IdentityInstance> =
                Api::namespaced(self.client.clone(), &reference.namespace);

            info!(
                name = %reference.name,
                namespace = %reference.namespace,
                "setting the IAM settings"
            );

            let patch = iam_patch(branding.as_ref());

            api.patch(
                &reference.name,
                &PatchParams::default(),
                &Patch::Merge(&patch),
            )
            .await
            .map_err(|error| GenesisError::Kubernetes {
                message: error.to_string(),
            })?;

            Ok(())
        })
    }

    fn restore_dump<'a>(
        &'a self,
        reference: &'a IdentityInstanceRef,
        request: &'a DumpRestoreRequest,
    ) -> BoxFuture<'a, Result<(), GenesisError>> {
        Box::pin(async move {
            let api: Api<IdentityInstance> =
                Api::namespaced(self.client.clone(), &reference.namespace);

            info!(
                name = %reference.name,
                namespace = %reference.namespace,
                restore = %request.id,
                "asking for a dump to be restored"
            );

            api.patch(
                &reference.name,
                &PatchParams::default(),
                &Patch::Merge(&dump_restore_patch(request)),
            )
            .await
            .map_err(|error| GenesisError::Kubernetes {
                message: error.to_string(),
            })?;

            Ok(())
        })
    }

    fn withdraw_dump_restore<'a>(
        &'a self,
        reference: &'a IdentityInstanceRef,
        id: &'a str,
    ) -> BoxFuture<'a, Result<(), GenesisError>> {
        Box::pin(async move {
            let api: Api<IdentityInstance> =
                Api::namespaced(self.client.clone(), &reference.namespace);

            info!(
                name = %reference.name,
                namespace = %reference.namespace,
                restore = %id,
                "withdrawing a settled dump restore request"
            );

            let patch = Patch::<()>::Json(withdraw_dump_restore_patch(id)?);

            match api
                .patch(&reference.name, &PatchParams::default(), &patch)
                .await
            {
                Err(error) if !withdrawal_is_settled(&error) => Err(GenesisError::Kubernetes {
                    message: error.to_string(),
                }),
                _ => Ok(()),
            }
        })
    }

    fn take_archive<'a>(
        &'a self,
        reference: &'a IdentityInstanceRef,
        name: &'a str,
    ) -> BoxFuture<'a, Result<(), GenesisError>> {
        Box::pin(async move {
            let api: Api<IdentityInstanceBackup> =
                Api::namespaced(self.client.clone(), &reference.namespace);

            info!(
                name = %reference.name,
                namespace = %reference.namespace,
                archive = %name,
                "asking for an archive"
            );

            // Server-side applied under the stable field manager, like
            // everything else here. Redelivery of the same action re-asserts
            // the same resource rather than creating a second one, which is
            // what makes the name matter: two names would be two archives of
            // the same database for one request.
            api.patch(
                name,
                &PatchParams::apply(FIELD_MANAGER).force(),
                &Patch::Apply(&to_archive(reference, name)),
            )
            .await
            .map_err(|error| GenesisError::Kubernetes {
                message: error.to_string(),
            })?;

            Ok(())
        })
    }

    fn is_ready<'a>(
        &'a self,
        reference: &'a IdentityInstanceRef,
    ) -> BoxFuture<'a, Result<bool, GenesisError>> {
        Box::pin(async move {
            let api: Api<IdentityInstance> =
                Api::namespaced(self.client.clone(), &reference.namespace);

            let instance =
                api.get_opt(&reference.name)
                    .await
                    .map_err(|error| GenesisError::Kubernetes {
                        message: error.to_string(),
                    })?;

            Ok(instance
                .and_then(|instance| instance.status)
                .is_some_and(|status| status.ready))
        })
    }

    fn database_uri<'a>(
        &'a self,
        reference: &'a IdentityInstanceRef,
    ) -> BoxFuture<'a, Result<String, GenesisError>> {
        Box::pin(async move {
            // The same convention the operator uses to name CloudNativePG's
            // cluster and the connection secret it generates for it: neither
            // is genesis's to invent, both are read from what already exists.
            let secret_name = format!("{}-db-app", reference.name);
            let secrets: Api<Secret> = Api::namespaced(self.client.clone(), &reference.namespace);

            let secret =
                secrets
                    .get(&secret_name)
                    .await
                    .map_err(|error| GenesisError::Kubernetes {
                        message: error.to_string(),
                    })?;

            let data = secret.data.ok_or_else(|| GenesisError::Kubernetes {
                message: format!("CNPG secret `{secret_name}` has no data"),
            })?;

            secret_data_value(&data, "uri").ok_or_else(|| GenesisError::Kubernetes {
                message: format!("CNPG secret `{secret_name}` missing `uri`"),
            })
        })
    }

    fn delete_namespace<'a>(
        &'a self,
        namespace: &'a str,
    ) -> BoxFuture<'a, Result<(), GenesisError>> {
        Box::pin(async move {
            let api: Api<Namespace> = Api::all(self.client.clone());

            info!(namespace = %namespace, "deleting namespace");

            if let Err(error) = api.delete(namespace, &DeleteParams::default()).await
                && !is_not_found(&error)
            {
                return Err(GenesisError::Kubernetes {
                    message: error.to_string(),
                });
            }

            Ok(())
        })
    }
}

fn secret_data_value(
    data: &BTreeMap<String, k8s_openapi::ByteString>,
    key: &str,
) -> Option<String> {
    data.get(key)
        .map(|value| String::from_utf8_lossy(&value.0).to_string())
}

fn to_tenant_policy(namespace: &str, admitted: &[String]) -> NetworkPolicy {
    let own_namespace = NetworkPolicyPeer {
        pod_selector: Some(LabelSelector::default()),
        ..Default::default()
    };

    let admitted_namespaces = admitted.iter().map(|name| NetworkPolicyPeer {
        namespace_selector: Some(LabelSelector {
            match_labels: Some(BTreeMap::from([(
                NAMESPACE_NAME_LABEL.to_string(),
                name.clone(),
            )])),
            ..Default::default()
        }),
        ..Default::default()
    });

    NetworkPolicy {
        metadata: ObjectMeta {
            name: Some(TENANT_POLICY.to_string()),
            namespace: Some(namespace.to_string()),
            labels: Some(BTreeMap::from([(
                MANAGED_BY_LABEL.to_string(),
                FIELD_MANAGER.to_string(),
            )])),
            ..Default::default()
        },
        spec: Some(NetworkPolicySpec {
            pod_selector: Some(LabelSelector::default()),
            policy_types: Some(vec!["Ingress".to_string()]),
            ingress: Some(vec![NetworkPolicyIngressRule {
                from: Some(
                    std::iter::once(own_namespace)
                        .chain(admitted_namespaces)
                        .collect(),
                ),
                ports: None,
            }]),
            egress: None,
        }),
    }
}

fn to_operator_binding(
    tenant_namespace: &str,
    role: &str,
    service_account: &str,
    operator_namespace: &str,
) -> RoleBinding {
    RoleBinding {
        metadata: ObjectMeta {
            name: Some(role.to_string()),
            namespace: Some(tenant_namespace.to_string()),
            labels: Some(BTreeMap::from([
                (MANAGED_BY_LABEL.to_string(), FIELD_MANAGER.to_string()),
                (
                    COMPONENT_LABEL.to_string(),
                    OPERATOR_SECRETS_COMPONENT.to_string(),
                ),
            ])),
            ..Default::default()
        },
        role_ref: RoleRef {
            api_group: "rbac.authorization.k8s.io".to_string(),
            kind: "ClusterRole".to_string(),
            name: role.to_string(),
        },
        subjects: Some(vec![Subject {
            api_group: None,
            kind: "ServiceAccount".to_string(),
            name: service_account.to_string(),
            namespace: Some(operator_namespace.to_string()),
        }]),
    }
}

pub(super) fn created_by_genesis(namespace: &Namespace) -> bool {
    namespace
        .metadata
        .labels
        .as_ref()
        .and_then(|labels| labels.get(MANAGED_BY_LABEL))
        .is_some_and(|manager| manager == FIELD_MANAGER)
}

fn admit(name: &str, existing: Option<&Namespace>) -> Result<(), GenesisError> {
    match existing {
        Some(existing) if !created_by_genesis(existing) => Err(GenesisError::ForeignNamespace {
            namespace: name.to_string(),
        }),
        _ => Ok(()),
    }
}

pub(super) fn is_not_found(error: &kube::Error) -> bool {
    matches!(error, kube::Error::Api(api_error) if api_error.code == 404)
}

/// The recurring archive, as the operator reconciles it.
///
/// Pure, so what genesis asks for can be asserted without a cluster.
/// One archive of an instance, named by the caller.
fn to_archive(reference: &IdentityInstanceRef, name: &str) -> IdentityInstanceBackup {
    IdentityInstanceBackup {
        metadata: ObjectMeta {
            name: Some(name.to_string()),
            namespace: Some(reference.namespace.clone()),
            ..Default::default()
        },
        spec: IdentityInstanceBackupSpec {
            identity_instance_ref: CrdIdentityInstanceRef {
                name: reference.name.clone(),
            },
            // The only mechanism a data plane can carry out today, as with the
            // schedule above: a field with one possible value reads like a
            // choice the control plane made.
            method: Default::default(),
        },
        status: None,
    }
}

fn to_archive_schedule(
    reference: &IdentityInstanceRef,
    archive: &DesiredArchive,
    owner: Option<OwnerReference>,
) -> IdentityInstanceBackupSchedule {
    IdentityInstanceBackupSchedule {
        metadata: ObjectMeta {
            name: Some(reference.name.clone()),
            namespace: Some(reference.namespace.clone()),
            // Without an owner it outlives the instance, and keeps asking for
            // archives of a cluster that is gone.
            owner_references: owner.map(|owner| vec![owner]),
            ..Default::default()
        },
        spec: IdentityInstanceBackupScheduleSpec {
            identity_instance_ref: CrdIdentityInstanceRef {
                name: reference.name.clone(),
            },
            schedule: archive.schedule.cron.clone(),
            zone: archive.schedule.zone.clone(),
            // The only mechanism a data plane can carry out today. The control
            // plane deliberately sends no method: a field with one possible
            // value reads like a choice.
            method: Default::default(),
            enabled: archive.schedule.enabled,
        },
        status: None,
    }
}

fn to_identity_instance(desired: &DesiredIdentityInstance) -> IdentityInstance {
    let provider = match desired.provider {
        IdentityInstanceProvider::Keycloak => IdentityProvider::Keycloak,
        IdentityInstanceProvider::Ferriskey => IdentityProvider::Ferriskey,
    };

    let ferriskey =
        matches!(desired.provider, IdentityInstanceProvider::Ferriskey).then(|| FerriskeyConfig {
            webapp_url: None,
            api_base_url: None,
            pooled_cell: false,
        });

    let spec = IdentityInstanceSpec {
        // Empty and skipped on serialisation, so this apply never claims the
        // webhook fields: they are written under their own field manager, and
        // an instance update applied from here must not wipe them.
        webhooks: Vec::new(),
        webhooks_revision: 0,
        webhook_requests: Vec::new(),
        agents: None,
        smtp: Vec::new(),
        iam_requests: Vec::new(),
        dump_restore: None,
        // Carried whole from the action. Both paths are the source's, computed
        // by the control plane because it owns the archive layout -- rebuilding
        // either here would be a second implementation of the prefix rule, and
        // one that read from the wrong prefix would restore somebody else's
        // data.
        restore: desired.restore.as_ref().map(|restore| RestoreConfig {
            destination_path: restore.destination_path.clone(),
            server_name: restore.server_name.clone(),
            backup_id: restore.backup_id.clone(),
        }),
        organisation_id: desired.organisation_id.clone(),
        provider,
        version: desired.version.clone(),
        hostname: desired.hostname.clone(),
        replicas: desired.replicas,
        stopped: desired.stopped,
        database: DatabaseConfig {
            mode: match desired.placement {
                DatabasePlacement::Managed => DatabaseMode::ManagedCluster,
                DatabasePlacement::Shared => DatabaseMode::Shared,
            },
            shared: None,
            managed_cluster: ManagedClusterConfig {
                instances: desired.database.instances,
                storage: ManagedClusterStorage {
                    size: desired.database.storage_size.clone(),
                    storage_class: None,
                },
                resources: ResourceRequirements {
                    requests: Some(ResourceList {
                        cpu: Some(desired.database.cpu_request.clone()),
                        memory: Some(desired.database.memory_request.clone()),
                    }),
                    limits: Some(ResourceList {
                        cpu: Some(desired.database.cpu_limit.clone()),
                        memory: Some(desired.database.memory_limit.clone()),
                    }),
                },
            },
        },
        ferriskey,
        ingress: None,
        allowed_cidrs: None,
        iam: None,
        // The layout comes from the control plane, which owns it. How to reach
        // the store is this data plane's own business, and is filled in here.
        backup: desired.archive.as_ref().map(|archive| BackupConfig {
            destination_path: archive.destination_path.clone(),
            endpoint_url: store_endpoint(),
            credentials_secret: ARCHIVE_CREDENTIALS_SECRET.to_string(),
            encryption: archive.encryption.clone(),
        }),
    };

    IdentityInstance {
        metadata: ObjectMeta {
            name: Some(desired.reference.name.clone()),
            namespace: Some(desired.reference.namespace.clone()),
            ..Default::default()
        },
        spec,
        status: None,
    }
}

/// `iam: null` removes the whole field, so clearing leaves nothing behind. When
/// set, the branding names every key (absent ones as null) because a merge
/// patch merges objects rather than replacing them.
pub fn dump_restore_patch(request: &DumpRestoreRequest) -> serde_json::Value {
    serde_json::json!({
        "spec": { "dumpRestore": {
            "id": request.id,
            "key": request.key,
            "requestedAt": request.requested_at.to_rfc3339(),
        } }
    })
}

pub fn withdraw_dump_restore_patch<T: serde::de::DeserializeOwned>(
    id: &str,
) -> Result<T, GenesisError> {
    serde_json::from_value(serde_json::json!([
        { "op": "test", "path": "/spec/dumpRestore/id", "value": id },
        { "op": "remove", "path": "/spec/dumpRestore" },
    ]))
    .map_err(|error| GenesisError::Internal {
        message: error.to_string(),
    })
}

fn withdrawal_is_settled(error: &kube::Error) -> bool {
    matches!(error, kube::Error::Api(response) if response.code == 404 || response.code == 422)
}

pub fn iam_patch(branding: Option<&Branding>) -> serde_json::Value {
    let iam = match branding {
        Some(branding) => serde_json::json!({ "branding": branding.to_resource() }),
        None => serde_json::Value::Null,
    };

    serde_json::json!({ "spec": { "iam": iam } })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::entities::identity_instance::{
        DesiredDatabase, DesiredRestore, IdentityInstanceRef,
    };
    use kube::error::ErrorResponse;

    fn desired(provider: IdentityInstanceProvider) -> DesiredIdentityInstance {
        DesiredIdentityInstance {
            restore: None,
            reference: IdentityInstanceRef {
                name: "deployment-b6a1c2d3-e4f5-4a6b-8c9d-0e1f2a3b4c5d".to_string(),
                namespace: "autharie-acme-prod".to_string(),
            },
            organisation_id: "9f8e7d6c-5b4a-3c2d-1e0f-a1b2c3d4e5f6".to_string(),
            provider,
            version: "25.0.0".to_string(),
            hostname: "acme-prod.autharie-acme-prod.autharie.local".to_string(),
            database: DesiredDatabase::from_reserved(500, 1024, 1, 1),
            replicas: 1,
            placement: DatabasePlacement::Managed,
            stopped: false,
            archive: None,
        }
    }

    fn namespace_labelled(labels: &[(&str, &str)]) -> Namespace {
        Namespace {
            metadata: ObjectMeta {
                name: Some("acme-prod".to_string()),
                labels: Some(
                    labels
                        .iter()
                        .map(|(key, value)| (key.to_string(), value.to_string()))
                        .collect(),
                ),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn admitted_namespaces(policy: &NetworkPolicy) -> Vec<String> {
        policy
            .spec
            .as_ref()
            .and_then(|spec| spec.ingress.as_ref())
            .into_iter()
            .flatten()
            .flat_map(|rule| rule.from.iter().flatten())
            .filter_map(|peer| peer.namespace_selector.as_ref())
            .filter_map(|selector| selector.match_labels.as_ref())
            .filter_map(|labels| labels.get(NAMESPACE_NAME_LABEL).cloned())
            .collect()
    }

    fn platform() -> Vec<String> {
        vec![
            "autharie-system".to_string(),
            "envoy-gateway-system".to_string(),
            "cnpg-system".to_string(),
        ]
    }

    #[test]
    fn a_tenant_policy_covers_every_pod_of_its_namespace_and_only_ingress() {
        let policy = to_tenant_policy("acme-prod", &platform());
        let spec = policy.spec.expect("a spec");

        assert_eq!(policy.metadata.namespace.as_deref(), Some("acme-prod"));
        assert_eq!(spec.pod_selector, Some(LabelSelector::default()));
        assert_eq!(spec.policy_types, Some(vec!["Ingress".to_string()]));
        assert_eq!(spec.egress, None);
    }

    #[test]
    fn a_tenant_policy_admits_its_own_pods_and_the_named_namespaces() {
        let policy = to_tenant_policy("acme-prod", &platform());

        assert_eq!(admitted_namespaces(&policy), platform());

        let peers = policy.spec.expect("a spec").ingress.expect("one rule")[0]
            .from
            .clone()
            .expect("peers");
        assert_eq!(
            peers[0],
            NetworkPolicyPeer {
                pod_selector: Some(LabelSelector::default()),
                ..Default::default()
            }
        );
    }

    #[test]
    fn a_tenant_policy_admits_no_other_tenant() {
        let policy = to_tenant_policy("acme-prod", &platform());
        let spec = policy.spec.expect("a spec");
        let rules = spec.ingress.expect("rules");

        assert_eq!(rules.len(), 1);

        let peers = rules[0].from.as_ref().expect("peers");
        assert_eq!(peers.len(), platform().len() + 1);
        assert!(
            peers.iter().all(|peer| peer.ip_block.is_none()
                && !(peer.pod_selector.is_some() && peer.namespace_selector.is_some())
                && peer.namespace_selector.as_ref().is_none_or(|selector| {
                    selector.match_expressions.is_none()
                        && selector
                            .match_labels
                            .as_ref()
                            .is_some_and(|labels| labels.len() == 1)
                })),
            "a peer admits more than one named namespace: {peers:?}"
        );
    }

    #[test]
    fn a_tenant_policy_is_recognised_as_genesis_s() {
        let policy = to_tenant_policy("acme-prod", &platform());

        assert_eq!(
            policy
                .metadata
                .labels
                .as_ref()
                .and_then(|labels| labels.get(MANAGED_BY_LABEL))
                .map(String::as_str),
            Some(FIELD_MANAGER)
        );
    }

    #[test]
    fn isolation_with_no_namespace_named_is_off() {
        assert_eq!(
            TenantIsolation::admitting(Vec::<String>::new()),
            TenantIsolation::Off
        );
        assert_eq!(TenantIsolation::admitting(["", " "]), TenantIsolation::Off);
    }

    #[test]
    fn isolation_keeps_the_namespaces_it_is_given_without_blanks() {
        assert_eq!(
            TenantIsolation::admitting(["autharie-system", " cnpg-system ", ""]),
            TenantIsolation::Ingress {
                admitted: vec!["autharie-system".to_string(), "cnpg-system".to_string()]
            }
        );
    }

    fn operator_binding() -> RoleBinding {
        to_operator_binding(
            "acme-prod",
            "autharie-operator-secrets",
            "autharie-operator",
            "autharie-system",
        )
    }

    #[test]
    fn the_operator_binding_is_named_after_the_role_and_lives_in_the_tenant() {
        let binding = operator_binding();

        assert_eq!(
            binding.metadata.name.as_deref(),
            Some("autharie-operator-secrets")
        );
        assert_eq!(binding.metadata.namespace.as_deref(), Some("acme-prod"));
    }

    #[test]
    fn the_operator_binding_references_the_cluster_role() {
        let role_ref = operator_binding().role_ref;

        assert_eq!(role_ref.kind, "ClusterRole");
        assert_eq!(role_ref.name, "autharie-operator-secrets");
        assert_eq!(role_ref.api_group, "rbac.authorization.k8s.io");
    }

    #[test]
    fn the_operator_binding_has_one_service_account_subject_in_the_operator_namespace() {
        let subjects = operator_binding().subjects.expect("subjects");

        assert_eq!(subjects.len(), 1);
        assert_eq!(subjects[0].kind, "ServiceAccount");
        assert_eq!(subjects[0].name, "autharie-operator");
        assert_eq!(subjects[0].namespace.as_deref(), Some("autharie-system"));
    }

    #[test]
    fn the_operator_binding_carries_both_labels() {
        let labels = operator_binding().metadata.labels.expect("labels");

        assert_eq!(
            labels.get(MANAGED_BY_LABEL).map(String::as_str),
            Some(FIELD_MANAGER)
        );
        assert_eq!(
            labels.get(COMPONENT_LABEL).map(String::as_str),
            Some("operator-secrets")
        );
    }

    #[test]
    fn operator_access_with_any_blank_part_is_off() {
        assert_eq!(OperatorAccess::binding("", "sa", "ns"), OperatorAccess::Off);
        assert_eq!(
            OperatorAccess::binding("role", " ", "ns"),
            OperatorAccess::Off
        );
        assert_eq!(
            OperatorAccess::binding("role", "sa", ""),
            OperatorAccess::Off
        );
    }

    #[test]
    fn operator_access_trims_what_it_keeps() {
        assert_eq!(
            OperatorAccess::binding(" role ", "sa ", " ns"),
            OperatorAccess::Bound {
                role: "role".to_string(),
                service_account: "sa".to_string(),
                namespace: "ns".to_string()
            }
        );
    }

    #[test]
    fn a_namespace_that_is_not_there_yet_is_admitted() {
        assert!(admit("acme-prod", None).is_ok());
    }

    #[test]
    fn a_namespace_genesis_created_is_admitted_again() {
        let existing = namespace_labelled(&[(MANAGED_BY_LABEL, FIELD_MANAGER)]);

        assert!(admit("acme-prod", Some(&existing)).is_ok());
    }

    #[test]
    fn a_namespace_nobody_labelled_is_refused() {
        let existing = Namespace {
            metadata: ObjectMeta {
                name: Some("kube-system".to_string()),
                ..Default::default()
            },
            ..Default::default()
        };

        let error = admit("kube-system", Some(&existing)).expect_err("not genesis's");

        assert!(
            matches!(&error, GenesisError::ForeignNamespace { namespace } if namespace == "kube-system"),
            "{error}"
        );
    }

    #[test]
    fn a_namespace_another_tool_manages_is_refused() {
        let existing = namespace_labelled(&[(MANAGED_BY_LABEL, "Helm")]);

        assert!(matches!(
            admit("acme-prod", Some(&existing)),
            Err(GenesisError::ForeignNamespace { .. })
        ));
    }

    #[test]
    fn a_stopped_instance_is_applied_stopped() {
        let stopped = DesiredIdentityInstance {
            stopped: true,
            ..desired(IdentityInstanceProvider::Ferriskey)
        };

        assert!(to_identity_instance(&stopped).spec.stopped);
    }

    #[test]
    fn a_running_instance_is_applied_running() {
        assert!(
            !to_identity_instance(&desired(IdentityInstanceProvider::Ferriskey))
                .spec
                .stopped
        );
    }

    /// The two paths are the source's, and they have to reach the CRD whole.
    /// A recovery whose prefix or server name was rebuilt on the way would
    /// read from somewhere nobody wrote to -- and CloudNativePG does not treat
    /// an empty prefix as an error, it comes up empty.
    #[test]
    fn a_recovery_carries_the_prefix_and_the_server_it_reads() {
        let mut desired = desired(IdentityInstanceProvider::Ferriskey);
        desired.restore = Some(DesiredRestore {
            destination_path: "s3://autharie-backups/an-org/the-source".to_string(),
            server_name: "deployment-the-source-db".to_string(),
            backup_id: Some("an-archive".to_string()),
        });

        let restore = to_identity_instance(&desired)
            .spec
            .restore
            .expect("the recovery lost what it reads");

        assert_eq!(
            restore.destination_path,
            "s3://autharie-backups/an-org/the-source"
        );
        assert_eq!(restore.server_name, "deployment-the-source-db");
        assert_eq!(restore.backup_id.as_deref(), Some("an-archive"));
    }

    /// An ordinary instance says nothing about restoring, so the operator
    /// bootstraps it empty. Absence is the statement, not an empty object.
    #[test]
    fn an_instance_nobody_restored_carries_no_recovery() {
        assert!(
            to_identity_instance(&desired(IdentityInstanceProvider::Ferriskey))
                .spec
                .restore
                .is_none()
        );
    }

    #[test]
    fn the_instance_carries_its_replicas_and_database_instances() {
        let mut sized = desired(IdentityInstanceProvider::Ferriskey);
        sized.replicas = 2;
        sized.database.instances = 3;

        let spec = to_identity_instance(&sized).spec;

        assert_eq!(spec.replicas, 2);
        assert_eq!(spec.database.managed_cluster.instances, 3);
    }

    fn archiving() -> DesiredIdentityInstance {
        DesiredIdentityInstance {
            restore: None,
            archive: Some(DesiredArchive {
                destination_path: "s3://autharie-backups/an-org/a-deployment".to_string(),
                encryption: Some("AES256".to_string()),
                schedule: crate::domain::entities::identity_instance::DesiredArchiveSchedule {
                    cron: "0 30 2 * * *".to_string(),
                    zone: "Europe/Paris".to_string(),
                    enabled: true,
                },
            }),
            ..desired(IdentityInstanceProvider::Ferriskey)
        }
    }

    /// The half of the chain that was missing: the operator has known how to
    /// build a `barmanObjectStore` section since the CRDs landed, and the only
    /// producer of an `IdentityInstance` wrote `backup: None`.
    #[test]
    fn an_instance_that_archives_carries_where_to() {
        let backup = to_identity_instance(&archiving())
            .spec
            .backup
            .expect("the instance archives");

        assert_eq!(
            backup.destination_path,
            "s3://autharie-backups/an-org/a-deployment"
        );
        assert_eq!(backup.credentials_secret, ARCHIVE_CREDENTIALS_SECRET);
        assert_eq!(backup.encryption.as_deref(), Some("AES256"));
    }

    #[test]
    fn a_shared_instance_still_carries_the_destination_for_its_dumps() {
        let shared = DesiredIdentityInstance {
            placement: DatabasePlacement::Shared,
            ..archiving()
        };

        let spec = to_identity_instance(&shared).spec;

        assert_eq!(spec.database.mode, DatabaseMode::Shared);
        assert_eq!(
            spec.backup.expect("dumps go somewhere").destination_path,
            "s3://autharie-backups/an-org/a-deployment"
        );
    }

    /// Absent, not empty. An empty `barmanObjectStore` is a destination of "",
    /// which CloudNativePG accepts and then fails on at archive time.
    #[test]
    fn an_instance_that_archives_nowhere_says_so_by_absence() {
        assert!(
            to_identity_instance(&desired(IdentityInstanceProvider::Ferriskey))
                .spec
                .backup
                .is_none()
        );
    }

    #[test]
    fn the_schedule_is_named_after_the_instance_it_belongs_to() {
        let instance = archiving();
        let schedule = to_archive_schedule(
            &instance.reference,
            instance.archive.as_ref().unwrap(),
            None,
        );

        // Named after the instance rather than generated: a second name would
        // be a second answer to when this is backed up, and every apply would
        // leave the previous one behind.
        assert_eq!(
            schedule.metadata.name.as_deref(),
            Some(instance.reference.name.as_str())
        );
        assert_eq!(
            schedule.metadata.namespace.as_deref(),
            Some(instance.reference.namespace.as_str())
        );
        assert_eq!(
            schedule.spec.identity_instance_ref.name,
            instance.reference.name
        );
    }

    /// Six fields, seconds first, and no `CRON_TZ` prefix: CloudNativePG's
    /// webhook counts whitespace separated fields and refuses seven.
    #[test]
    fn the_schedule_travels_local_with_its_zone_beside_it() {
        let instance = archiving();
        let schedule = to_archive_schedule(
            &instance.reference,
            instance.archive.as_ref().unwrap(),
            None,
        );

        assert_eq!(schedule.spec.schedule, "0 30 2 * * *");
        assert_eq!(schedule.spec.schedule.split_whitespace().count(), 6);
        assert_eq!(schedule.spec.zone, "Europe/Paris");
        assert!(schedule.spec.enabled);
    }

    #[test]
    fn maps_keycloak_desired_state_without_a_ferriskey_block() {
        let resource = to_identity_instance(&desired(IdentityInstanceProvider::Keycloak));

        assert_eq!(
            resource.metadata.name.as_deref(),
            Some("deployment-b6a1c2d3-e4f5-4a6b-8c9d-0e1f2a3b4c5d")
        );
        assert_eq!(
            resource.metadata.namespace.as_deref(),
            Some("autharie-acme-prod")
        );
        assert_eq!(resource.spec.provider, IdentityProvider::Keycloak);
        assert_eq!(
            resource.spec.hostname,
            "acme-prod.autharie-acme-prod.autharie.local"
        );
        assert!(resource.spec.ferriskey.is_none());
    }

    /// A shared database keeps its destination for the dumps, and must still
    /// get no schedule: the operator would make a ScheduledBackup of it for a
    /// cluster the instance does not have.
    #[test]
    fn only_a_managed_database_gets_an_archive_schedule() {
        let managed = archiving();
        let shared = DesiredIdentityInstance {
            placement: DatabasePlacement::Shared,
            ..archiving()
        };

        assert!(scheduled_archive(&managed).is_some());
        assert!(shared.archive.is_some(), "the dumps still need it");
        assert!(scheduled_archive(&shared).is_none());
    }

    #[test]
    fn a_shared_placement_becomes_the_shared_database_mode() {
        let managed = to_identity_instance(&desired(IdentityInstanceProvider::Ferriskey));
        let shared = to_identity_instance(&DesiredIdentityInstance {
            placement: DatabasePlacement::Shared,
            ..desired(IdentityInstanceProvider::Ferriskey)
        });

        assert_eq!(managed.spec.database.mode, DatabaseMode::ManagedCluster);
        assert_eq!(shared.spec.database.mode, DatabaseMode::Shared);
        assert_eq!(shared.spec.database.shared, None);
    }

    #[test]
    fn maps_ferriskey_desired_state_with_a_ferriskey_block() {
        let resource = to_identity_instance(&desired(IdentityInstanceProvider::Ferriskey));

        assert_eq!(resource.spec.provider, IdentityProvider::Ferriskey);
        assert!(resource.spec.ferriskey.is_some());
    }

    #[test]
    fn not_found_is_recognized_from_a_404_api_error() {
        let not_found = kube::Error::Api(ErrorResponse {
            status: "Failure".to_string(),
            message: "identityinstances.autharie.fr \"x\" not found".to_string(),
            reason: "NotFound".to_string(),
            code: 404,
        });
        let conflict = kube::Error::Api(ErrorResponse {
            status: "Failure".to_string(),
            message: "conflict".to_string(),
            reason: "Conflict".to_string(),
            code: 409,
        });

        assert!(is_not_found(&not_found));
        assert!(!is_not_found(&conflict));
    }

    #[test]
    fn the_spec_genesis_applies_never_names_the_webhook_fields() {
        let applied = serde_json::to_value(to_identity_instance(&desired(
            IdentityInstanceProvider::Ferriskey,
        )))
        .expect("serialises");

        for key in ["webhooks", "webhooksRevision", "webhookRequests"] {
            assert!(applied["spec"].get(key).is_none(), "{key}");
        }
    }

    #[test]
    fn the_applied_instance_never_names_the_dump_restore() {
        let applied = serde_json::to_value(to_identity_instance(&desired(
            IdentityInstanceProvider::Ferriskey,
        )))
        .expect("serialises");

        assert!(applied["spec"].get("dumpRestore").is_none());
    }

    #[test]
    fn the_dump_restore_patch_names_only_spec_dump_restore() {
        let patch = dump_restore_patch(&DumpRestoreRequest {
            id: "r-1".to_string(),
            key: "dumps/d/a.dump".to_string(),
            requested_at: "2026-01-01T00:00:00Z".parse().unwrap(),
        });

        assert_eq!(
            patch,
            serde_json::json!({
                "spec": { "dumpRestore": {
                    "id": "r-1",
                    "key": "dumps/d/a.dump",
                    "requestedAt": "2026-01-01T00:00:00+00:00",
                } }
            })
        );
    }

    #[test]
    fn the_withdrawal_tests_the_id_before_removing_the_request() {
        let patch: serde_json::Value = withdraw_dump_restore_patch("r-1").unwrap();

        assert_eq!(
            patch,
            serde_json::json!([
                { "op": "test", "path": "/spec/dumpRestore/id", "value": "r-1" },
                { "op": "remove", "path": "/spec/dumpRestore" },
            ])
        );
        let typed: Result<Patch<()>, GenesisError> =
            withdraw_dump_restore_patch("r-1").map(Patch::Json);
        assert!(typed.is_ok());
    }

    #[test]
    fn a_replaced_or_missing_request_counts_as_withdrawn() {
        let answer = |code: u16| {
            kube::Error::Api(ErrorResponse {
                status: "Failure".to_string(),
                message: String::new(),
                reason: String::new(),
                code,
            })
        };

        assert!(withdrawal_is_settled(&answer(422)));
        assert!(withdrawal_is_settled(&answer(404)));
        assert!(!withdrawal_is_settled(&answer(500)));
        assert!(!withdrawal_is_settled(&answer(409)));
    }

    #[test]
    fn clearing_the_branding_removes_spec_iam() {
        assert_eq!(
            iam_patch(None),
            serde_json::json!({ "spec": { "iam": null } })
        );
    }

    #[test]
    fn setting_the_branding_nulls_what_is_not_named() {
        let branding = Branding {
            colors: None,
            radius: Some(4),
        };

        let patch = iam_patch(Some(&branding));

        assert_eq!(
            patch,
            serde_json::json!({
                "spec": { "iam": { "branding": { "colors": null, "radius": 4 } } }
            })
        );
    }
}
