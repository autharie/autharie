use uuid::Uuid;

use crate::domain::entities::deployment_payload::{DatabasePlacement, DeploymentPayloadV1};
use crate::domain::error::GenesisError;

/// Identifies the `IdentityInstance` custom resource that corresponds to a deployment.
///
/// The name is derived deterministically from `deployment_id` so that redelivering the
/// same event (create, update, or a retry after a lost ack) always targets the same
/// resource instead of minting a new one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IdentityInstanceRef {
    pub name: String,
    pub namespace: String,
}

/// What a deletion came to by the time it was accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removal {
    /// Nothing is left of the instance.
    Gone,
    /// The operator still has to release what the instance holds.
    UnderWay,
}

impl IdentityInstanceRef {
    pub fn for_deployment(deployment_id: Uuid, namespace: impl Into<String>) -> Self {
        Self {
            name: format!("deployment-{deployment_id}"),
            namespace: namespace.into(),
        }
    }
}

/// A DNS-1123 label: lowercase alphanumerics and hyphens, no run of hyphens,
/// none at either end.
///
/// Deployment names are free text (a customer can call one "Acme Prod"), and
/// this is what keeps the local `.autharie.local` hostname fallback below a
/// valid one. Duplicated from the equivalent helper in `autharie-domain` rather
/// than depending on that crate: genesis-core consumes JSON action-event
/// payloads from the broker and deliberately shares no Rust types with the control
/// plane.
fn slug(value: &str) -> String {
    let mut out = String::with_capacity(value.len());

    for character in value.chars() {
        if character.is_ascii_alphanumeric() {
            out.extend(character.to_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }

    out.trim_matches('-').to_string()
}

/// Identity provider to deploy, decoded from the payload's `kind` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityInstanceProvider {
    Keycloak,
    Ferriskey,
}

impl IdentityInstanceProvider {
    pub fn parse(kind: &str) -> Result<Self, GenesisError> {
        match kind.to_ascii_lowercase().as_str() {
            "keycloak" => Ok(Self::Keycloak),
            "ferriskey" => Ok(Self::Ferriskey),
            other => Err(GenesisError::InvalidPayload {
                message: format!("unknown deployment kind `{other}`"),
            }),
        }
    }
}

/// Database sizing for the `IdentityInstance`.
///
/// Built from the size the control plane reserved when it placed the
/// deployment, so the disk this asks Kubernetes for is the disk that was
/// accounted for on the data plane. It used to be a fixed default applied to
/// every instance, which meant placement and reality were unrelated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesiredDatabase {
    pub instances: i32,
    pub storage_size: String,
    pub cpu_request: String,
    pub memory_request: String,
    pub cpu_limit: String,
    pub memory_limit: String,
}

impl DesiredDatabase {
    /// The request is what the control plane reserved; the limit is twice it,
    /// so a burst does not take a database down while still bounding what one
    /// deployment can take from its neighbours.
    pub fn from_reserved(
        cpu_millis: u32,
        memory_mib: u32,
        storage_gib: u32,
        instances: i32,
    ) -> Self {
        Self {
            instances,
            storage_size: format!("{storage_gib}Gi"),
            cpu_request: format!("{cpu_millis}m"),
            memory_request: format!("{memory_mib}Mi"),
            cpu_limit: format!("{}m", cpu_millis.saturating_mul(2)),
            memory_limit: format!("{}Mi", memory_mib.saturating_mul(2)),
        }
    }
}

/// The desired state of an `IdentityInstance`, in domain terms. The adapter maps this to
/// the actual `autharie_crds::v1alpha::identity_instance::IdentityInstance` custom resource.
#[derive(Debug, Clone, PartialEq)]
pub struct DesiredIdentityInstance {
    pub reference: IdentityInstanceRef,
    pub organisation_id: String,
    pub provider: IdentityInstanceProvider,
    pub version: String,
    pub hostname: String,
    pub database: DesiredDatabase,

    pub replicas: i32,

    pub placement: DatabasePlacement,

    pub stopped: bool,

    /// Where this instance archives. `None` is an installation that archives
    /// nowhere, and it leaves an existing schedule alone: the control plane
    /// saying nothing is not the same as it saying stop.
    pub archive: Option<DesiredArchive>,

    /// Where this instance's database comes from, when it is a recovery.
    ///
    /// Set once, at creation. An instance already running is not rebuilt by
    /// this arriving later, and the operator does not act on it for a cluster
    /// that already exists.
    pub restore: Option<DesiredRestore>,
}

/// What a recovery reads to come up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesiredRestore {
    pub destination_path: String,
    pub server_name: String,
    pub backup_id: Option<String>,
}

/// What the data plane needs in order to archive this instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesiredArchive {
    pub destination_path: String,
    pub encryption: Option<String>,
    pub schedule: DesiredArchiveSchedule,
}

/// When archives are taken, in the zone they are written in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesiredArchiveSchedule {
    pub cron: String,
    pub zone: String,
    pub enabled: bool,
}

const MIN_COUNT: i32 = 1;
const MAX_COUNT: i32 = 5;

fn bounded_count(name: &str, value: Option<i32>) -> Result<i32, GenesisError> {
    let value = value.unwrap_or(MIN_COUNT);

    if (MIN_COUNT..=MAX_COUNT).contains(&value) {
        Ok(value)
    } else {
        Err(GenesisError::InvalidPayload {
            message: format!("`{name}` must be between {MIN_COUNT} and {MAX_COUNT}, got {value}"),
        })
    }
}

impl DesiredIdentityInstance {
    pub fn from_payload(payload: &DeploymentPayloadV1) -> Result<Self, GenesisError> {
        let provider = IdentityInstanceProvider::parse(&payload.kind)?;
        let replicas = bounded_count("replicas", payload.replicas)?;
        let database_instances = bounded_count("database_instances", payload.database_instances)?;
        let reference =
            IdentityInstanceRef::for_deployment(payload.deployment_id, payload.namespace.clone());
        // The control plane decides this now -- slug(name) under whichever
        // domain it publishes DNS records into, scoped by organisation so two
        // of them naming a deployment alike do not collide. Falling back to
        // `slug(name).autharie.local` is only for a payload with no domain
        // configured, or one recorded before the control plane sent this at
        // all -- both look the same here. Local dev only, so no organisation
        // segment: a laptop is one person, not the multi-tenant estate the
        // real domain has to scope for.
        let hostname = payload
            .hostname
            .clone()
            .unwrap_or_else(|| format!("{}.autharie.local", slug(&payload.name)));

        Ok(Self {
            reference,
            organisation_id: payload.organisation_id.to_string(),
            provider,
            version: payload.version.clone(),
            hostname,
            database: DesiredDatabase::from_reserved(
                payload.cpu_millis(),
                payload.memory_mib(),
                payload.storage_gib(),
                database_instances,
            ),
            replicas,
            placement: payload.database,
            stopped: payload.stopped,
            // Kept for a shared database too. There it is not a base backup
            // destination: the operator reads it as where the daily dump goes,
            // and creates no CloudNativePG backup object from it.
            archive: payload.archive.as_ref().map(|archive| DesiredArchive {
                destination_path: archive.destination_path.clone(),
                encryption: archive.encryption.clone(),
                schedule: DesiredArchiveSchedule {
                    cron: archive.schedule.cron.clone(),
                    zone: archive.schedule.zone.clone(),
                    enabled: archive.schedule.enabled,
                },
            }),
            restore: payload.restore.as_ref().map(|restore| DesiredRestore {
                destination_path: restore.destination_path.clone(),
                server_name: restore.server_name.clone(),
                backup_id: restore.backup_id.clone(),
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::entities::deployment_payload::{ArchivePayloadV1, ArchiveSchedulePayloadV1};

    fn payload() -> DeploymentPayloadV1 {
        DeploymentPayloadV1 {
            restore: None,
            deployment_id: Uuid::parse_str("b6a1c2d3-e4f5-4a6b-8c9d-0e1f2a3b4c5d").unwrap(),
            dataplane_id: Uuid::nil(),
            organisation_id: Uuid::parse_str("9f8e7d6c-5b4a-3c2d-1e0f-a1b2c3d4e5f6").unwrap(),
            name: "acme-prod".to_string(),
            kind: "keycloak".to_string(),
            version: "25.0.0".to_string(),
            namespace: "autharie-acme-prod".to_string(),
            created_by: Uuid::nil(),
            cpu_millis: None,
            memory_mib: None,
            storage_gib: None,
            archive: None,
            hostname: None,
            replicas: None,
            database_instances: None,
            database: DatabasePlacement::Managed,
            stopped: false,
            dump_restore: None,
        }
    }

    #[test]
    fn a_running_payload_gives_a_running_instance() {
        assert!(
            !DesiredIdentityInstance::from_payload(&payload())
                .unwrap()
                .stopped
        );
    }

    #[test]
    fn a_stopped_payload_gives_a_stopped_instance() {
        let mut stopped = payload();
        stopped.stopped = true;

        assert!(
            DesiredIdentityInstance::from_payload(&stopped)
                .unwrap()
                .stopped
        );
    }

    #[test]
    fn a_shared_database_keeps_the_destination_its_dumps_are_written_to() {
        let mut shared = payload();
        shared.database = DatabasePlacement::Shared;
        shared.archive = Some(ArchivePayloadV1 {
            destination_path: "s3://bucket/org/dep".to_string(),
            encryption: None,
            schedule: ArchiveSchedulePayloadV1 {
                cron: "0 30 2 * * *".to_string(),
                zone: "UTC".to_string(),
                enabled: true,
            },
        });

        assert_eq!(
            DesiredIdentityInstance::from_payload(&shared)
                .unwrap()
                .archive
                .map(|archive| archive.destination_path),
            Some("s3://bucket/org/dep".to_string())
        );

        shared.database = DatabasePlacement::Managed;
        assert!(
            DesiredIdentityInstance::from_payload(&shared)
                .unwrap()
                .archive
                .is_some()
        );
    }

    #[test]
    fn a_shared_payload_gives_a_shared_placement_and_any_other_a_managed_one() {
        assert_eq!(
            DesiredIdentityInstance::from_payload(&payload())
                .unwrap()
                .placement,
            DatabasePlacement::Managed
        );

        let mut shared = payload();
        shared.database = DatabasePlacement::Shared;
        assert_eq!(
            DesiredIdentityInstance::from_payload(&shared)
                .unwrap()
                .placement,
            DatabasePlacement::Shared
        );
    }

    #[test]
    fn a_payload_without_counts_gives_one_and_one() {
        let desired = DesiredIdentityInstance::from_payload(&payload()).unwrap();

        assert_eq!(desired.replicas, 1);
        assert_eq!(desired.database.instances, 1);
    }

    #[test]
    fn a_payload_with_counts_carries_them() {
        let mut sized = payload();
        sized.replicas = Some(2);
        sized.database_instances = Some(3);

        let desired = DesiredIdentityInstance::from_payload(&sized).unwrap();

        assert_eq!(desired.replicas, 2);
        assert_eq!(desired.database.instances, 3);
    }

    #[test]
    fn counts_outside_one_to_five_are_refused() {
        for bad in [0, 6, -1] {
            let mut replicas = payload();
            replicas.replicas = Some(bad);
            assert!(matches!(
                DesiredIdentityInstance::from_payload(&replicas),
                Err(GenesisError::InvalidPayload { .. })
            ));

            let mut database = payload();
            database.database_instances = Some(bad);
            assert!(matches!(
                DesiredIdentityInstance::from_payload(&database),
                Err(GenesisError::InvalidPayload { .. })
            ));
        }
    }

    #[test]
    fn reference_is_deterministic_from_deployment_id() {
        let a = IdentityInstanceRef::for_deployment(
            Uuid::parse_str("b6a1c2d3-e4f5-4a6b-8c9d-0e1f2a3b4c5d").unwrap(),
            "ns",
        );
        let b = IdentityInstanceRef::for_deployment(
            Uuid::parse_str("b6a1c2d3-e4f5-4a6b-8c9d-0e1f2a3b4c5d").unwrap(),
            "ns",
        );

        assert_eq!(a, b);
        assert_eq!(a.name, "deployment-b6a1c2d3-e4f5-4a6b-8c9d-0e1f2a3b4c5d");
    }

    #[test]
    fn provider_parses_case_insensitively() {
        assert_eq!(
            IdentityInstanceProvider::parse("Keycloak").unwrap(),
            IdentityInstanceProvider::Keycloak
        );
        assert_eq!(
            IdentityInstanceProvider::parse("ferriskey").unwrap(),
            IdentityInstanceProvider::Ferriskey
        );
        assert!(IdentityInstanceProvider::parse("bogus").is_err());
    }

    #[test]
    fn desired_state_is_built_from_payload() {
        let desired = DesiredIdentityInstance::from_payload(&payload()).unwrap();

        assert_eq!(desired.reference.namespace, "autharie-acme-prod");
        assert_eq!(desired.provider, IdentityInstanceProvider::Keycloak);
        assert_eq!(desired.version, "25.0.0");
        assert_eq!(
            desired.organisation_id,
            "9f8e7d6c-5b4a-3c2d-1e0f-a1b2c3d4e5f6"
        );
    }

    /// No domain configured, or an action recorded before the control plane
    /// carried this at all -- both look like `hostname: None` here, and both
    /// keep exactly what genesis has always invented: the deployment's own
    /// name, slugged, under `.autharie.local` -- no organisation or namespace
    /// segment, since this fallback only ever fires on a single-user laptop.
    #[test]
    fn a_payload_with_no_hostname_falls_back_to_the_invented_one() {
        let desired = DesiredIdentityInstance::from_payload(&payload()).unwrap();

        assert_eq!(desired.hostname, "acme-prod.autharie.local");
    }

    /// Deployment names are free text -- this is what keeps the invented
    /// hostname a valid DNS label even when the name is not one.
    #[test]
    fn a_payload_with_no_hostname_slugs_its_free_text_name() {
        let mut untidy = payload();
        untidy.name = "Acme Prod!!".to_string();

        let desired = DesiredIdentityInstance::from_payload(&untidy).unwrap();

        assert_eq!(desired.hostname, "acme-prod.autharie.local");
    }

    /// The point of #282: once the control plane decides a hostname, genesis
    /// uses exactly that one rather than formatting its own -- the two would
    /// otherwise drift, and nothing would resolve to what genesis actually
    /// creates.
    #[test]
    fn a_payload_with_a_hostname_uses_it_verbatim() {
        let mut with_hostname = payload();
        with_hostname.hostname = Some("acme-prod.acme.autharie.fr".to_string());

        let desired = DesiredIdentityInstance::from_payload(&with_hostname).unwrap();

        assert_eq!(desired.hostname, "acme-prod.acme.autharie.fr");
    }
}

/// The upgrade custom resource to create, and where.
///
/// Named after the deployment rather than after the step, so a replay finds
/// what it wrote last time. A name carrying the target version would make
/// every retry a new resource, and the second one would race the first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesiredUpgrade {
    pub name: String,
    pub namespace: String,
    /// The `IdentityInstance` this upgrade drives. The operator matches on
    /// this rather than on the upgrade's own name.
    pub instance_name: String,
    pub target_version: String,
    pub run_id: Option<uuid::Uuid>,
}

impl DesiredUpgrade {
    pub fn for_deployment(
        deployment_id: uuid::Uuid,
        namespace: impl Into<String>,
        target_version: impl Into<String>,
    ) -> Self {
        let namespace = namespace.into();
        let instance = IdentityInstanceRef::for_deployment(deployment_id, namespace.clone());

        Self {
            name: format!("upgrade-{deployment_id}"),
            namespace,
            instance_name: instance.name,
            target_version: target_version.into(),
            run_id: None,
        }
    }

    pub fn with_run_id(self, run_id: Option<uuid::Uuid>) -> Self {
        Self { run_id, ..self }
    }

    pub fn reference(&self) -> UpgradeRef {
        UpgradeRef {
            name: self.name.clone(),
            namespace: self.namespace.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeRef {
    pub name: String,
    pub namespace: String,
}

/// An upgrade resource that is already there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InFlightUpgrade {
    pub target_version: String,
    pub conclusion: Option<UpgradeConclusion>,
    pub reason: Option<String>,
    pub run_id: Option<uuid::Uuid>,
}

impl InFlightUpgrade {
    pub fn unconcluded(target_version: impl Into<String>) -> Self {
        Self {
            target_version: target_version.into(),
            conclusion: None,
            reason: None,
            run_id: None,
        }
    }

    pub fn concluded_as(self, conclusion: UpgradeConclusion) -> Self {
        Self {
            conclusion: Some(conclusion),
            ..self
        }
    }
}

/// How the operator ended an upgrade it will not touch again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpgradeConclusion {
    RolledBack,
    Failed,
}
