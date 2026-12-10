use std::collections::BTreeMap;

use autharie_crds::v1alpha::identity_instance_upgrade::{
    IdentityInstanceRef as CrdInstanceRef, IdentityInstanceUpgrade, IdentityInstanceUpgradeSpec,
    UpgradeOutcome, UpgradeStrategy,
};
use kube::api::{DeleteParams, PostParams};
use kube::core::ObjectMeta;
use kube::{Api, Client};
use tracing::info;

use crate::domain::entities::identity_instance::{
    DesiredUpgrade, InFlightUpgrade, UpgradeConclusion, UpgradeRef,
};
use crate::domain::error::GenesisError;
use crate::domain::ports::{BoxFuture, IdentityInstanceUpgradePort};

pub const UPGRADE_RUN_ID_ANNOTATION: &str = "autharie.fr/upgrade-run-id";

pub fn resource(desired: &DesiredUpgrade) -> IdentityInstanceUpgrade {
    let annotations = desired.run_id.map(|run_id| {
        BTreeMap::from([(UPGRADE_RUN_ID_ANNOTATION.to_string(), run_id.to_string())])
    });

    IdentityInstanceUpgrade {
        metadata: ObjectMeta {
            name: Some(desired.name.clone()),
            namespace: Some(desired.namespace.clone()),
            annotations,
            ..Default::default()
        },
        spec: IdentityInstanceUpgradeSpec {
            identity_instance_ref: CrdInstanceRef {
                name: desired.instance_name.clone(),
            },
            target_version: desired.target_version.clone(),
            strategy: UpgradeStrategy::Rolling,
            // The control plane has already decided. Its own approval
            // gate is what the client policy will use in V4; a second
            // gate here would be one nobody ever opens.
            approved: true,
        },
        status: None,
    }
}

pub fn observed(upgrade: &IdentityInstanceUpgrade) -> InFlightUpgrade {
    let status = upgrade.status.as_ref();

    InFlightUpgrade {
        target_version: upgrade.spec.target_version.clone(),
        conclusion: status.and_then(|status| status.outcome.as_ref()).map(
            |outcome| match outcome {
                UpgradeOutcome::RolledBack => UpgradeConclusion::RolledBack,
                UpgradeOutcome::Failed => UpgradeConclusion::Failed,
            },
        ),
        reason: status.and_then(|status| status.error.clone().or_else(|| status.message.clone())),
        run_id: upgrade
            .metadata
            .annotations
            .as_ref()
            .and_then(|annotations| annotations.get(UPGRADE_RUN_ID_ANNOTATION))
            .and_then(|value| uuid::Uuid::parse_str(value).ok()),
    }
}

pub struct KubeIdentityInstanceUpgradePort {
    client: Client,
}

impl KubeIdentityInstanceUpgradePort {
    pub fn new(client: Client) -> Self {
        Self { client }
    }

    pub async fn from_env() -> Result<Self, GenesisError> {
        let client = Client::try_default()
            .await
            .map_err(|error| GenesisError::Kubernetes {
                message: format!("failed to build Kubernetes client: {error}"),
            })?;

        Ok(Self::new(client))
    }
}

impl IdentityInstanceUpgradePort for KubeIdentityInstanceUpgradePort {
    fn find<'a>(
        &'a self,
        reference: &'a UpgradeRef,
    ) -> BoxFuture<'a, Result<Option<InFlightUpgrade>, GenesisError>> {
        Box::pin(async move {
            let upgrades: Api<IdentityInstanceUpgrade> =
                Api::namespaced(self.client.clone(), &reference.namespace);

            let found = upgrades.get_opt(&reference.name).await.map_err(|error| {
                GenesisError::Kubernetes {
                    message: format!("failed to read upgrade '{}': {error}", reference.name),
                }
            })?;

            Ok(found.as_ref().map(observed))
        })
    }

    fn create<'a>(
        &'a self,
        desired: &'a DesiredUpgrade,
    ) -> BoxFuture<'a, Result<(), GenesisError>> {
        Box::pin(async move {
            let upgrades: Api<IdentityInstanceUpgrade> =
                Api::namespaced(self.client.clone(), &desired.namespace);

            let upgrade = resource(desired);

            match upgrades.create(&PostParams::default(), &upgrade).await {
                Ok(_) => {
                    info!(
                        name = %desired.name,
                        namespace = %desired.namespace,
                        target = %desired.target_version,
                        "created the upgrade"
                    );
                    Ok(())
                }
                // Created between the find and the create. The find already
                // decided this step is the right one, so losing that race is
                // not a failure: the resource that won says the same thing.
                Err(kube::Error::Api(response)) if response.code == 409 => {
                    info!(
                        name = %desired.name,
                        namespace = %desired.namespace,
                        "the upgrade was created concurrently; leaving it alone"
                    );
                    Ok(())
                }
                Err(error) => Err(GenesisError::Kubernetes {
                    message: format!("failed to create upgrade '{}': {error}", desired.name),
                }),
            }
        })
    }

    fn replace<'a>(
        &'a self,
        desired: &'a DesiredUpgrade,
    ) -> BoxFuture<'a, Result<(), GenesisError>> {
        Box::pin(async move {
            let upgrades: Api<IdentityInstanceUpgrade> =
                Api::namespaced(self.client.clone(), &desired.namespace);

            match upgrades
                .delete(&desired.name, &DeleteParams::default())
                .await
            {
                Ok(_) => {}
                Err(kube::Error::Api(response)) if response.code == 404 => {}
                Err(error) => {
                    return Err(GenesisError::Kubernetes {
                        message: format!("failed to delete upgrade '{}': {error}", desired.name),
                    });
                }
            }

            upgrades
                .create(&PostParams::default(), &resource(desired))
                .await
                .map_err(|error| GenesisError::Kubernetes {
                    message: format!(
                        "failed to recreate upgrade '{}' (retried; an AlreadyExists means the deleted one is still terminating): {error}",
                        desired.name
                    ),
                })?;

            info!(
                name = %desired.name,
                namespace = %desired.namespace,
                target = %desired.target_version,
                "replaced the concluded upgrade"
            );
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use autharie_crds::v1alpha::identity_instance_upgrade::IdentityInstanceUpgradeStatus;
    use uuid::Uuid;

    const DEPLOYMENT: Uuid = Uuid::from_u128(1);

    #[test]
    fn the_resource_records_the_run_id_as_an_annotation() {
        let run = Uuid::from_u128(0xaa);
        let desired =
            DesiredUpgrade::for_deployment(DEPLOYMENT, "tenant-a", "26.0.1").with_run_id(Some(run));

        let upgrade = resource(&desired);

        let annotations = upgrade.metadata.annotations.expect("annotated");
        assert_eq!(
            annotations.get("autharie.fr/upgrade-run-id"),
            Some(&run.to_string())
        );
    }

    #[test]
    fn the_resource_has_no_annotation_without_a_run_id() {
        let desired = DesiredUpgrade::for_deployment(DEPLOYMENT, "tenant-a", "26.0.1");

        assert!(resource(&desired).metadata.annotations.is_none());
    }

    fn upgrade_with(status: Option<IdentityInstanceUpgradeStatus>) -> IdentityInstanceUpgrade {
        let mut upgrade = resource(&DesiredUpgrade::for_deployment(
            DEPLOYMENT, "tenant-a", "26.0.1",
        ));
        upgrade.status = status;
        upgrade
    }

    #[test]
    fn a_status_without_an_outcome_is_not_concluded() {
        let observed = observed(&upgrade_with(
            Some(IdentityInstanceUpgradeStatus::default()),
        ));

        assert_eq!(observed.conclusion, None);
        assert_eq!(observed.target_version, "26.0.1");
    }

    #[test]
    fn a_rolled_back_status_is_read_with_its_error_before_its_message() {
        let status = IdentityInstanceUpgradeStatus {
            outcome: Some(UpgradeOutcome::RolledBack),
            message: Some("rolled back".to_string()),
            error: Some("image pull failed".to_string()),
            ..Default::default()
        };

        let observed = observed(&upgrade_with(Some(status)));

        assert_eq!(observed.conclusion, Some(UpgradeConclusion::RolledBack));
        assert_eq!(observed.reason.as_deref(), Some("image pull failed"));
    }

    #[test]
    fn the_message_stands_in_when_there_is_no_error() {
        let status = IdentityInstanceUpgradeStatus {
            outcome: Some(UpgradeOutcome::Failed),
            message: Some("rolled back".to_string()),
            ..Default::default()
        };

        let observed = observed(&upgrade_with(Some(status)));

        assert_eq!(observed.conclusion, Some(UpgradeConclusion::Failed));
        assert_eq!(observed.reason.as_deref(), Some("rolled back"));
    }

    #[test]
    fn the_run_id_is_read_back_only_when_it_is_a_uuid() {
        let run = Uuid::from_u128(0xaa);
        let desired =
            DesiredUpgrade::for_deployment(DEPLOYMENT, "tenant-a", "26.0.1").with_run_id(Some(run));
        assert_eq!(observed(&resource(&desired)).run_id, Some(run));

        let mut garbled = resource(&desired);
        garbled
            .metadata
            .annotations
            .get_or_insert_with(Default::default)
            .insert(UPGRADE_RUN_ID_ANNOTATION.to_string(), "nope".to_string());
        assert_eq!(observed(&garbled).run_id, None);
    }
}
