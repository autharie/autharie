use std::sync::Arc;

use tracing::{info, warn};
use uuid::Uuid;

use crate::domain::entities::action_event::ActionEvent;
use crate::domain::entities::deployment_payload::DeploymentPayloadV1;
use crate::domain::entities::dump_restore::DumpRestoreRequest;
use crate::domain::entities::identity_instance::IdentityInstanceRef;
use crate::domain::entities::outcome::DeploymentOutcomeReport;
use crate::domain::error::GenesisError;
use crate::domain::ports::{BoxFuture, EventHandler, IdentityInstancePort, OutcomePublisher};

const DUMP_SUFFIX: &str = ".dump";
const NOT_A_DUMP_OF_THIS_DEPLOYMENT: &str = "not a dump of this deployment";

pub struct DumpRestoreEventHandler {
    identity_instances: Arc<dyn IdentityInstancePort>,
    outcomes: Arc<dyn OutcomePublisher>,
}

impl DumpRestoreEventHandler {
    pub fn new(
        identity_instances: Arc<dyn IdentityInstancePort>,
        outcomes: Arc<dyn OutcomePublisher>,
    ) -> Self {
        Self {
            identity_instances,
            outcomes,
        }
    }

    fn is_dump_of(deployment_id: Uuid, key: &str) -> bool {
        let Some(file) = key.strip_prefix(&format!("dumps/{deployment_id}/")) else {
            return false;
        };
        file.strip_suffix(DUMP_SUFFIX)
            .is_some_and(|stem| !stem.is_empty() && !stem.contains('/') && !stem.contains(".."))
    }
}

impl EventHandler for DumpRestoreEventHandler {
    fn routing_key(&self) -> &str {
        "deployment.restore_dump"
    }

    fn handle<'a>(&'a self, event: ActionEvent) -> BoxFuture<'a, Result<(), GenesisError>> {
        Box::pin(async move {
            let payload = DeploymentPayloadV1::from_value(&event.payload)?;
            let Some(section) = payload.dump_restore.as_ref() else {
                return Err(GenesisError::InvalidPayload {
                    message: "a restore_dump action carries no dump_restore section".to_string(),
                });
            };

            if !Self::is_dump_of(payload.deployment_id, &section.key) {
                warn!(
                    deployment_id = %payload.deployment_id,
                    key = %section.key,
                    "refusing to restore a dump that is not this deployment's"
                );
                return self
                    .outcomes
                    .publish(DeploymentOutcomeReport::dump_restore_failed(
                        payload.deployment_id,
                        section.id.clone(),
                        NOT_A_DUMP_OF_THIS_DEPLOYMENT,
                    ))
                    .await;
            }

            let reference = IdentityInstanceRef::for_deployment(
                payload.deployment_id,
                payload.namespace.clone(),
            );
            let request = DumpRestoreRequest {
                id: section.id.clone(),
                key: section.key.clone(),
                requested_at: section.requested_at,
            };

            info!(
                deployment_id = %payload.deployment_id,
                restore = %request.id,
                "asking for a dump to be restored"
            );

            self.identity_instances
                .restore_dump(&reference, &request)
                .await
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::Utc;
    use serde_json::json;

    use super::*;
    use crate::domain::entities::iam_settings_payload::Branding;
    use crate::domain::entities::identity_instance::DesiredIdentityInstance;
    use crate::domain::entities::identity_instance::Removal;

    const DEPLOYMENT: Uuid = Uuid::from_u128(0xb6a1c2d3_e4f5_4a6b_8c9d_0e1f2a3b4c5d);
    const OTHER: Uuid = Uuid::from_u128(2);
    const ACTION: Uuid = Uuid::from_u128(7);
    const REQUEST: &str = "restore-1";
    const REQUESTED_AT: &str = "2026-01-01T00:00:00Z";

    #[derive(Default)]
    struct FakeInstances {
        patched: Mutex<Vec<(IdentityInstanceRef, DumpRestoreRequest)>>,
        fail_patch: bool,
    }

    impl FakeInstances {
        fn patched(&self) -> Vec<(IdentityInstanceRef, DumpRestoreRequest)> {
            self.patched.lock().unwrap().clone()
        }
    }

    impl IdentityInstancePort for FakeInstances {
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
            reference: &'a IdentityInstanceRef,
            request: &'a DumpRestoreRequest,
        ) -> BoxFuture<'a, Result<(), GenesisError>> {
            Box::pin(async move {
                if self.fail_patch {
                    return Err(GenesisError::Kubernetes {
                        message: "the API server is down".to_string(),
                    });
                }
                self.patched
                    .lock()
                    .unwrap()
                    .push((reference.clone(), request.clone()));
                Ok(())
            })
        }

        fn withdraw_dump_restore<'a>(
            &'a self,
            _reference: &'a IdentityInstanceRef,
            _id: &'a str,
        ) -> BoxFuture<'a, Result<(), GenesisError>> {
            Box::pin(async { Ok(()) })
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

    #[derive(Default)]
    struct FakeOutcomes {
        published: Mutex<Vec<DeploymentOutcomeReport>>,
    }

    impl OutcomePublisher for FakeOutcomes {
        fn publish<'a>(
            &'a self,
            report: DeploymentOutcomeReport,
        ) -> BoxFuture<'a, Result<(), GenesisError>> {
            self.published.lock().unwrap().push(report);
            Box::pin(async { Ok(()) })
        }
    }

    fn event_with(section: Option<(&str, String)>) -> ActionEvent {
        let mut payload = json!({
            "deployment_id": DEPLOYMENT,
            "dataplane_id": Uuid::from_u128(3),
            "organisation_id": Uuid::from_u128(4),
            "name": "acme-free",
            "kind": "ferriskey",
            "version": "26.0.1",
            "namespace": "autharie-acme-free",
            "created_by": Uuid::from_u128(5),
            "database": "shared",
        });
        if let Some((id, key)) = section {
            payload["dump_restore"] = json!({ "id": id, "key": key, "requested_at": REQUESTED_AT });
        }
        ActionEvent {
            action_id: ACTION,
            deployment_id: Some(DEPLOYMENT),
            dataplane_id: Uuid::from_u128(3),
            routing_key: "deployment.restore_dump".to_string(),
            version: 1,
            payload,
            occurred_at: Utc::now(),
        }
    }

    fn own_key() -> String {
        format!("dumps/{DEPLOYMENT}/20260101T020304Z.dump")
    }

    fn handler(
        instances: FakeInstances,
    ) -> (
        DumpRestoreEventHandler,
        Arc<FakeInstances>,
        Arc<FakeOutcomes>,
    ) {
        let instances = Arc::new(instances);
        let outcomes = Arc::new(FakeOutcomes::default());
        (
            DumpRestoreEventHandler::new(instances.clone(), outcomes.clone()),
            instances,
            outcomes,
        )
    }

    #[test]
    fn answers_to_the_restore_dump_routing_key() {
        let (handler, _, _) = handler(FakeInstances::default());

        assert_eq!(handler.routing_key(), "deployment.restore_dump");
    }

    #[tokio::test]
    async fn it_patches_the_request_with_its_time_and_returns_without_waiting() {
        let (handler, instances, outcomes) = handler(FakeInstances::default());

        handler
            .handle(event_with(Some((REQUEST, own_key()))))
            .await
            .expect("handled");

        let patched = instances.patched();
        assert_eq!(patched.len(), 1);
        assert_eq!(patched[0].0.name, format!("deployment-{DEPLOYMENT}"));
        assert_eq!(patched[0].0.namespace, "autharie-acme-free");
        assert_eq!(patched[0].1.id, REQUEST);
        assert_eq!(patched[0].1.key, own_key());
        assert_eq!(
            patched[0].1.requested_at.to_rfc3339(),
            "2026-01-01T00:00:00+00:00"
        );
        assert!(outcomes.published.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_dump_of_another_deployment_is_refused_without_patching() {
        let (handler, instances, outcomes) = handler(FakeInstances::default());
        let key = format!("dumps/{OTHER}/20260101T020304Z.dump");

        handler
            .handle(event_with(Some((REQUEST, key))))
            .await
            .expect("handled");

        assert!(instances.patched().is_empty());
        let published = outcomes.published.lock().unwrap();
        assert_eq!(published[0].outcome, "dump_restore_failed");
        assert_eq!(published[0].restore_id.as_deref(), Some(REQUEST));
        assert_eq!(
            published[0].reason.as_deref(),
            Some("not a dump of this deployment")
        );
    }

    #[tokio::test]
    async fn keys_that_are_not_a_single_dump_file_under_the_prefix_are_refused() {
        for key in [
            format!("dumps/{DEPLOYMENT}/../{OTHER}/a.dump"),
            format!("dumps/{DEPLOYMENT}/nested/a.dump"),
            format!("dumps/{DEPLOYMENT}/a.sql"),
            format!("dumps/{DEPLOYMENT}/.dump"),
            format!("dumps/{DEPLOYMENT}/"),
            format!("{DEPLOYMENT}/a.dump"),
            "dumps/not-a-uuid/a.dump".to_string(),
        ] {
            let (handler, instances, outcomes) = handler(FakeInstances::default());

            handler
                .handle(event_with(Some((REQUEST, key.clone()))))
                .await
                .expect("handled");

            assert!(instances.patched().is_empty(), "{key}");
            assert_eq!(
                outcomes.published.lock().unwrap()[0].outcome,
                "dump_restore_failed",
                "{key}"
            );
        }
    }

    #[tokio::test]
    async fn a_payload_without_the_section_is_an_error_and_nothing_happens() {
        let (handler, instances, outcomes) = handler(FakeInstances::default());

        let result = handler.handle(event_with(None)).await;

        assert!(matches!(result, Err(GenesisError::InvalidPayload { .. })));
        assert!(instances.patched().is_empty());
        assert!(outcomes.published.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_section_without_a_request_time_is_an_error() {
        let (handler, instances, _) = handler(FakeInstances::default());
        let mut event = event_with(Some((REQUEST, own_key())));
        event.payload["dump_restore"]
            .as_object_mut()
            .unwrap()
            .remove("requested_at");

        let result = handler.handle(event).await;

        assert!(matches!(result, Err(GenesisError::InvalidPayload { .. })));
        assert!(instances.patched().is_empty());
    }

    #[tokio::test]
    async fn a_kubernetes_error_is_returned_and_nothing_is_published() {
        let (handler, _, outcomes) = handler(FakeInstances {
            fail_patch: true,
            ..Default::default()
        });

        let result = handler.handle(event_with(Some((REQUEST, own_key())))).await;

        assert!(matches!(result, Err(GenesisError::Kubernetes { .. })));
        assert!(outcomes.published.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_redelivery_writes_the_same_request_again() {
        let (handler, instances, _) = handler(FakeInstances::default());

        handler
            .handle(event_with(Some((REQUEST, own_key()))))
            .await
            .expect("first");
        handler
            .handle(event_with(Some((REQUEST, own_key()))))
            .await
            .expect("second");

        let patched = instances.patched();
        assert_eq!(patched.len(), 2);
        assert_eq!(patched[0], patched[1]);
    }
}
