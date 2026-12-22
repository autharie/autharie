use autharie_crds::v1alpha::identity_instance::{DumpRestorePhase, IdentityInstance};
use tracing::warn;
use uuid::Uuid;

use crate::domain::entities::identity_instance::IdentityInstanceRef;
use crate::domain::entities::outcome::DeploymentOutcomeReport;
use crate::domain::ports::{IdentityInstancePort, OutcomePublisher};

const FAILED_WITHOUT_MESSAGE: &str = "the restore failed";

pub fn report_for(
    deployment_id: Uuid,
    instance: &IdentityInstance,
) -> Option<DeploymentOutcomeReport> {
    let request = instance.spec.dump_restore.as_ref()?;
    let status = instance.status.as_ref()?.dump_restore.as_ref()?;
    if status.id != request.id {
        return None;
    }

    match status.phase {
        DumpRestorePhase::Running => None,
        DumpRestorePhase::Succeeded => Some(DeploymentOutcomeReport::dump_restore_succeeded(
            deployment_id,
            status.id.as_str(),
        )),
        DumpRestorePhase::Failed => Some(DeploymentOutcomeReport::dump_restore_failed(
            deployment_id,
            status.id.as_str(),
            status
                .message
                .clone()
                .unwrap_or_else(|| FAILED_WITHOUT_MESSAGE.to_string()),
        )),
    }
}

pub async fn settle(
    outcomes: &dyn OutcomePublisher,
    instances: &dyn IdentityInstancePort,
    reference: &IdentityInstanceRef,
    report: DeploymentOutcomeReport,
) {
    let Some(id) = report.restore_id.clone() else {
        return;
    };
    let deployment_id = report.deployment_id;

    if let Err(err) = outcomes.publish(report).await {
        warn!(%err, %deployment_id, restore = %id, "failed to publish a dump restore outcome");
        return;
    }

    if let Err(err) = instances.withdraw_dump_restore(reference, &id).await {
        warn!(%err, %deployment_id, restore = %id, "failed to withdraw a settled dump restore");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use autharie_crds::v1alpha::identity_instance::{
        DumpRestoreRequest, DumpRestoreStatus, IdentityInstanceSpec, IdentityInstanceStatus,
    };
    use serde_json::json;

    use super::*;
    use crate::domain::entities::dump_restore::DumpRestoreRequest as DomainRequest;
    use crate::domain::entities::iam_settings_payload::Branding;
    use crate::domain::entities::identity_instance::DesiredIdentityInstance;
    use crate::domain::entities::identity_instance::Removal;
    use crate::domain::error::GenesisError;
    use crate::domain::ports::BoxFuture;

    const DEPLOYMENT: Uuid = Uuid::from_u128(1);

    fn spec() -> IdentityInstanceSpec {
        serde_json::from_value(json!({
            "organisationId": "org",
            "provider": "ferriskey",
            "version": "1.0.0",
            "hostname": "auth.acme.test",
            "database": { "mode": "shared", "managedCluster": { "storage": { "size": "1Gi" }, "resources": {} } },
        }))
        .unwrap()
    }

    fn instance(
        asked: Option<&str>,
        status: Option<(&str, DumpRestorePhase, Option<&str>)>,
    ) -> IdentityInstance {
        let mut spec = spec();
        spec.dump_restore = asked.map(|id| DumpRestoreRequest {
            id: id.to_string(),
            key: "dumps/d/a.dump".to_string(),
            requested_at: "2026-01-01T00:00:00Z".to_string(),
        });
        let mut instance = IdentityInstance::new("deployment-1", spec);
        instance.status = status.map(|(id, phase, message)| IdentityInstanceStatus {
            dump_restore: Some(DumpRestoreStatus {
                id: id.to_string(),
                phase,
                message: message.map(str::to_string),
            }),
            ..Default::default()
        });
        instance
    }

    #[test]
    fn no_request_reports_nothing() {
        assert_eq!(
            report_for(
                DEPLOYMENT,
                &instance(None, Some(("r-1", DumpRestorePhase::Succeeded, None)))
            ),
            None
        );
    }

    #[test]
    fn a_request_without_a_status_reports_nothing() {
        assert_eq!(report_for(DEPLOYMENT, &instance(Some("r-1"), None)), None);
    }

    #[test]
    fn the_status_of_another_id_reports_nothing() {
        assert_eq!(
            report_for(
                DEPLOYMENT,
                &instance(
                    Some("r-2"),
                    Some(("r-1", DumpRestorePhase::Succeeded, None))
                )
            ),
            None
        );
    }

    #[test]
    fn a_running_restore_reports_nothing() {
        assert_eq!(
            report_for(
                DEPLOYMENT,
                &instance(Some("r-1"), Some(("r-1", DumpRestorePhase::Running, None)))
            ),
            None
        );
    }

    #[test]
    fn a_succeeded_restore_reports_success_with_its_id() {
        let report = report_for(
            DEPLOYMENT,
            &instance(
                Some("r-1"),
                Some(("r-1", DumpRestorePhase::Succeeded, None)),
            ),
        )
        .expect("a report");

        assert_eq!(report.outcome, "dump_restore_succeeded");
        assert_eq!(report.deployment_id, DEPLOYMENT);
        assert_eq!(report.restore_id.as_deref(), Some("r-1"));
        assert_eq!(report.reason, None);
    }

    #[test]
    fn a_failed_restore_reports_its_message_or_a_default() {
        let with = report_for(
            DEPLOYMENT,
            &instance(
                Some("r-1"),
                Some(("r-1", DumpRestorePhase::Failed, Some("job failed"))),
            ),
        )
        .expect("a report");
        let without = report_for(
            DEPLOYMENT,
            &instance(Some("r-1"), Some(("r-1", DumpRestorePhase::Failed, None))),
        )
        .expect("a report");

        assert_eq!(with.outcome, "dump_restore_failed");
        assert_eq!(with.reason.as_deref(), Some("job failed"));
        assert_eq!(with.restore_id.as_deref(), Some("r-1"));
        assert_eq!(without.reason.as_deref(), Some("the restore failed"));
    }

    #[derive(Default)]
    struct Spy {
        events: Mutex<Vec<String>>,
        fail_publish: bool,
    }

    impl Spy {
        fn events(&self) -> Vec<String> {
            self.events.lock().unwrap().clone()
        }
    }

    impl OutcomePublisher for Spy {
        fn publish<'a>(
            &'a self,
            report: DeploymentOutcomeReport,
        ) -> BoxFuture<'a, Result<(), GenesisError>> {
            Box::pin(async move {
                if self.fail_publish {
                    return Err(GenesisError::MessageBus {
                        message: "down".to_string(),
                    });
                }
                self.events
                    .lock()
                    .unwrap()
                    .push(format!("publish {}", report.outcome));
                Ok(())
            })
        }
    }

    impl IdentityInstancePort for Spy {
        fn apply<'a>(
            &'a self,
            _desired: &'a DesiredIdentityInstance,
        ) -> BoxFuture<'a, Result<(), GenesisError>> {
            Box::pin(async { Ok(()) })
        }

        fn delete<'a>(
            &'a self,
            _reference: &'a IdentityInstanceRef,
        ) -> BoxFuture<'a, Result<Removal, GenesisError>> {
            Box::pin(async { Ok(Removal::Gone) })
        }

        fn set_allowed_cidrs<'a>(
            &'a self,
            _reference: &'a IdentityInstanceRef,
            _ranges: Option<Vec<String>>,
        ) -> BoxFuture<'a, Result<(), GenesisError>> {
            Box::pin(async { Ok(()) })
        }

        fn set_iam<'a>(
            &'a self,
            _reference: &'a IdentityInstanceRef,
            _branding: Option<Branding>,
        ) -> BoxFuture<'a, Result<(), GenesisError>> {
            Box::pin(async { Ok(()) })
        }

        fn restore_dump<'a>(
            &'a self,
            _reference: &'a IdentityInstanceRef,
            _request: &'a DomainRequest,
        ) -> BoxFuture<'a, Result<(), GenesisError>> {
            Box::pin(async { Ok(()) })
        }

        fn withdraw_dump_restore<'a>(
            &'a self,
            _reference: &'a IdentityInstanceRef,
            id: &'a str,
        ) -> BoxFuture<'a, Result<(), GenesisError>> {
            Box::pin(async move {
                self.events.lock().unwrap().push(format!("withdraw {id}"));
                Ok(())
            })
        }

        fn take_archive<'a>(
            &'a self,
            _reference: &'a IdentityInstanceRef,
            _name: &'a str,
        ) -> BoxFuture<'a, Result<(), GenesisError>> {
            Box::pin(async { Ok(()) })
        }

        fn is_ready<'a>(
            &'a self,
            _reference: &'a IdentityInstanceRef,
        ) -> BoxFuture<'a, Result<bool, GenesisError>> {
            Box::pin(async { Ok(true) })
        }

        fn database_uri<'a>(
            &'a self,
            _reference: &'a IdentityInstanceRef,
        ) -> BoxFuture<'a, Result<String, GenesisError>> {
            Box::pin(async { Ok(String::new()) })
        }

        fn delete_namespace<'a>(
            &'a self,
            _namespace: &'a str,
        ) -> BoxFuture<'a, Result<(), GenesisError>> {
            Box::pin(async { Ok(()) })
        }
    }

    fn reference() -> IdentityInstanceRef {
        IdentityInstanceRef::for_deployment(DEPLOYMENT, "ns")
    }

    #[tokio::test]
    async fn the_request_is_withdrawn_only_after_the_report_is_published() {
        let spy = Spy::default();

        settle(
            &spy,
            &spy,
            &reference(),
            DeploymentOutcomeReport::dump_restore_succeeded(DEPLOYMENT, "r-1"),
        )
        .await;

        assert_eq!(
            spy.events(),
            vec!["publish dump_restore_succeeded", "withdraw r-1"]
        );
    }

    #[tokio::test]
    async fn a_report_that_could_not_be_published_keeps_the_request() {
        let spy = Spy {
            fail_publish: true,
            ..Default::default()
        };

        settle(
            &spy,
            &spy,
            &reference(),
            DeploymentOutcomeReport::dump_restore_failed(DEPLOYMENT, "r-1", "nope"),
        )
        .await;

        assert!(spy.events().is_empty());
    }
}
