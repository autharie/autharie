use std::sync::Arc;

use chrono::{DateTime, Utc};
use tracing::{debug, info};

use crate::domain::entities::action_event::ActionEvent;
use crate::domain::entities::iam_payload::IamRequestPayloadV1;
use crate::domain::entities::identity_instance::IdentityInstanceRef;
use crate::domain::error::GenesisError;
use crate::domain::ports::{BoxFuture, EventHandler, IamPort};

pub struct IamRequestEventHandler<P> {
    port: Arc<P>,
    now: fn() -> DateTime<Utc>,
}

impl<P: IamPort> IamRequestEventHandler<P> {
    pub fn new(port: Arc<P>) -> Self {
        Self::with_clock(port, Utc::now)
    }

    pub fn with_clock(port: Arc<P>, now: fn() -> DateTime<Utc>) -> Self {
        Self { port, now }
    }
}

impl<P: IamPort> EventHandler for IamRequestEventHandler<P> {
    fn routing_key(&self) -> &str {
        "deployment.iam.request"
    }

    fn handle<'a>(&'a self, event: ActionEvent) -> BoxFuture<'a, Result<(), GenesisError>> {
        Box::pin(async move {
            let payload = IamRequestPayloadV1::from_value(&event.payload)?;

            if payload.entry.expires_at <= (self.now)() {
                debug!(
                    deployment_id = %payload.deployment_id,
                    request_id = %payload.entry.request_id,
                    "dropping an IAM request that expired before it was written"
                );
                return Ok(());
            }

            let reference =
                IdentityInstanceRef::for_deployment(payload.deployment_id, &payload.namespace);

            info!(
                deployment_id = %payload.deployment_id,
                request_id = %payload.entry.request_id,
                "asking the operator for an IAM request"
            );

            self.port.request(&reference, &payload.entry).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::entities::iam_payload::IamRequestEntry;
    use chrono::TimeZone;
    use serde_json::{Value, json};
    use std::sync::Mutex;
    use uuid::Uuid;

    const DEPLOYMENT: Uuid = Uuid::from_u128(1);
    const REQUEST: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a11";
    const SEARCH: &str = "jane.doe@example.com";

    #[derive(Default)]
    struct FakeInstance {
        requests: Mutex<Vec<(IdentityInstanceRef, IamRequestEntry)>>,
        fail: Mutex<bool>,
    }

    impl IamPort for FakeInstance {
        async fn request<'a>(
            &'a self,
            reference: &'a IdentityInstanceRef,
            request: &'a IamRequestEntry,
        ) -> Result<(), GenesisError> {
            if *self.fail.lock().expect("not poisoned") {
                return Err(GenesisError::Kubernetes {
                    message: "down".to_string(),
                });
            }
            self.requests
                .lock()
                .expect("not poisoned")
                .push((reference.clone(), request.clone()));
            Ok(())
        }

        async fn drop_requests<'a>(
            &'a self,
            _reference: &'a IdentityInstanceRef,
            _request_ids: &'a [&'a str],
        ) -> Result<(), GenesisError> {
            Ok(())
        }
    }

    fn noon() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, 24, 12, 0, 0).unwrap()
    }

    fn handler(port: &Arc<FakeInstance>) -> IamRequestEventHandler<FakeInstance> {
        IamRequestEventHandler::with_clock(Arc::clone(port), noon)
    }

    fn event(payload: Value) -> ActionEvent {
        ActionEvent {
            action_id: Uuid::new_v4(),
            deployment_id: Some(DEPLOYMENT),
            dataplane_id: Uuid::new_v4(),
            routing_key: "deployment.iam.request".to_string(),
            version: 1,
            payload,
            occurred_at: Utc::now(),
        }
    }

    fn payload(expires_at: &str) -> Value {
        json!({
            "deployment_id": DEPLOYMENT,
            "namespace": "tenant-a",
            "request_id": REQUEST,
            "realm": "master",
            "operation": { "type": "applications.list", "page": 1, "limit": 25, "search": SEARCH },
            "sealing_key": { "kty": "RSA", "n": "AQAB", "e": "AQAB", "alg": "RSA-OAEP-256" },
            "expires_at": expires_at,
        })
    }

    #[test]
    fn the_handler_answers_to_the_frozen_routing_key() {
        let port = Arc::new(FakeInstance::default());

        assert_eq!(handler(&port).routing_key(), "deployment.iam.request");
    }

    #[tokio::test]
    async fn spec_iam_10_the_request_is_written_to_the_deployments_own_instance() {
        let port = Arc::new(FakeInstance::default());

        handler(&port)
            .handle(event(payload("2026-10-24T12:05:00Z")))
            .await
            .expect("written");

        let requests = port.requests.lock().expect("not poisoned");
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].0.namespace, "tenant-a");
        assert_eq!(requests[0].0.name, format!("deployment-{DEPLOYMENT}"));
        assert_eq!(requests[0].1.request_id, REQUEST);
        assert_eq!(requests[0].1.realm, "master");
    }

    #[tokio::test]
    async fn a_request_that_has_already_expired_is_not_written() {
        let port = Arc::new(FakeInstance::default());

        handler(&port)
            .handle(event(payload("2026-10-24T11:59:59Z")))
            .await
            .expect("dropped, not failed");
        handler(&port)
            .handle(event(payload("2026-10-24T12:00:00Z")))
            .await
            .expect("dropped, not failed");

        assert!(port.requests.lock().expect("not poisoned").is_empty());
    }

    #[tokio::test]
    async fn an_invalid_payload_never_reaches_the_port() {
        let port = Arc::new(FakeInstance::default());
        let mut bad = payload("2026-10-24T12:05:00Z");
        bad["operation"] = json!({ "type": "users.delete" });

        let error = handler(&port)
            .handle(event(bad))
            .await
            .expect_err("invalid");

        assert!(matches!(error, GenesisError::InvalidPayload { .. }));
        assert!(port.requests.lock().expect("not poisoned").is_empty());
    }

    #[tokio::test]
    async fn spec_iam_applications_2_an_invalid_application_body_never_reaches_the_port() {
        for operation in [
            json!({ "type": "applications.create", "name": "", "kind": "spa", "client_id": "a" }),
            json!({ "type": "applications.update", "id": SEARCH }),
            json!({ "type": "applications.delete", "id": "nope" }),
        ] {
            let port = Arc::new(FakeInstance::default());
            let mut bad = payload("2026-10-24T12:05:00Z");
            bad["operation"] = operation;

            let error = handler(&port)
                .handle(event(bad))
                .await
                .expect_err("invalid");

            assert!(matches!(error, GenesisError::InvalidPayload { .. }));
            assert!(port.requests.lock().expect("not poisoned").is_empty());
        }
    }

    #[tokio::test]
    async fn spec_iam_applications_2_a_valid_application_body_is_written_as_is() {
        let port = Arc::new(FakeInstance::default());
        let mut good = payload("2026-10-24T12:05:00Z");
        good["operation"] = json!({ "type": "applications.delete", "id": REQUEST });

        handler(&port).handle(event(good)).await.expect("written");

        let requests = port.requests.lock().expect("not poisoned");
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].1.operation,
            format!(r#"{{"type":"applications.delete","id":"{REQUEST}"}}"#)
        );
    }

    #[tokio::test]
    async fn spec_iam_application_detail_3_an_extended_update_and_a_reveal_are_written_as_is() {
        for operation in [
            json!({
                "type": "applications.update", "id": REQUEST,
                "access_token_lifetime": null,
                "redirect_uris": [{ "value": "https://a.test/cb", "enabled": false }]
            }),
            json!({ "type": "applications.reveal_secret", "id": REQUEST }),
        ] {
            let port = Arc::new(FakeInstance::default());
            let mut good = payload("2026-10-24T12:05:00Z");
            good["operation"] = operation.clone();

            handler(&port).handle(event(good)).await.expect("written");

            let requests = port.requests.lock().expect("not poisoned");
            assert_eq!(requests.len(), 1);
            let stored: Value = serde_json::from_str(&requests[0].1.operation).unwrap();
            assert_eq!(stored, operation);
        }
    }

    #[tokio::test]
    async fn spec_iam_roles_2_each_role_body_is_written_as_is() {
        for operation in [
            json!({ "type": "roles.list", "page": 1, "limit": 25 }),
            json!({ "type": "roles.get", "id": REQUEST }),
            json!({
                "type": "roles.create", "name": "Auditor", "description": "Reads",
                "permissions": ["audit:read"]
            }),
            json!({
                "type": "roles.update", "id": REQUEST, "description": null, "permissions": []
            }),
            json!({ "type": "roles.delete", "id": REQUEST }),
        ] {
            let port = Arc::new(FakeInstance::default());
            let mut good = payload("2026-10-24T12:05:00Z");
            good["operation"] = operation.clone();

            handler(&port).handle(event(good)).await.expect("written");

            let requests = port.requests.lock().expect("not poisoned");
            assert_eq!(requests.len(), 1);
            let stored: Value = serde_json::from_str(&requests[0].1.operation).unwrap();
            assert_eq!(stored, operation);
        }
    }

    #[tokio::test]
    async fn spec_iam_roles_2_an_invalid_role_body_never_reaches_the_port() {
        for operation in [
            json!({ "type": "roles.create", "name": "" }),
            json!({ "type": "roles.create", "name": "R", "permissions": ["a b"] }),
            json!({ "type": "roles.update", "id": REQUEST }),
            json!({ "type": "roles.delete", "id": "nope" }),
        ] {
            let port = Arc::new(FakeInstance::default());
            let mut bad = payload("2026-10-24T12:05:00Z");
            bad["operation"] = operation;

            let error = handler(&port)
                .handle(event(bad))
                .await
                .expect_err("invalid");

            assert!(matches!(error, GenesisError::InvalidPayload { .. }));
            assert!(port.requests.lock().expect("not poisoned").is_empty());
        }
    }

    #[tokio::test]
    async fn spec_iam_organisations_2_each_body_is_written_as_is() {
        for operation in [
            json!({ "type": "organisations.list", "page": 1, "limit": 25 }),
            json!({ "type": "organisations.get", "id": REQUEST }),
            json!({
                "type": "organisations.create", "name": "Acme", "alias": "acme",
                "domain": "acme.com", "enabled": true, "redirect_url": "https://acme.com/cb"
            }),
            json!({
                "type": "organisations.update", "id": REQUEST, "description": null,
                "domain": null, "redirect_url": null
            }),
            json!({ "type": "organisations.delete", "id": REQUEST }),
        ] {
            let port = Arc::new(FakeInstance::default());
            let mut good = payload("2026-10-24T12:05:00Z");
            good["operation"] = operation.clone();

            handler(&port).handle(event(good)).await.expect("written");

            let requests = port.requests.lock().expect("not poisoned");
            assert_eq!(requests.len(), 1);
            let stored: Value = serde_json::from_str(&requests[0].1.operation).unwrap();
            assert_eq!(stored, operation);
        }
    }

    #[tokio::test]
    async fn spec_iam_organisations_2_an_invalid_body_never_reaches_the_port() {
        for operation in [
            json!({ "type": "organisations.create", "name": "", "alias": "a" }),
            json!({ "type": "organisations.create", "name": "A", "alias": "Bad Alias" }),
            json!({ "type": "organisations.create", "name": "A", "alias": "a", "domain": "x y" }),
            json!({ "type": "organisations.update", "id": REQUEST }),
            json!({ "type": "organisations.delete", "id": "nope" }),
        ] {
            let port = Arc::new(FakeInstance::default());
            let mut bad = payload("2026-10-24T12:05:00Z");
            bad["operation"] = operation;

            let error = handler(&port)
                .handle(event(bad))
                .await
                .expect_err("invalid");

            assert!(matches!(error, GenesisError::InvalidPayload { .. }));
            assert!(port.requests.lock().expect("not poisoned").is_empty());
        }
    }

    #[tokio::test]
    async fn spec_iam_email_templates_2_each_body_is_written_as_is() {
        for operation in [
            json!({ "type": "email_templates.list", "page": 1, "limit": 25 }),
            json!({ "type": "email_templates.get", "id": REQUEST }),
            json!({ "type": "email_templates.variables", "email_type": "magic_link" }),
            json!({ "type": "email_templates.export", "id": REQUEST, "format": "mjml" }),
            json!({
                "type": "email_templates.create", "name": "Welcome",
                "email_type": "reset_password", "mjml": "<mjml/>"
            }),
            json!({
                "type": "email_templates.create", "name": "Welcome",
                "email_type": "reset_password", "structure": { "children": [] }
            }),
            json!({ "type": "email_templates.rename", "id": REQUEST, "name": "New" }),
            json!({
                "type": "email_templates.update", "id": REQUEST,
                "structure": { "children": [] }
            }),
            json!({
                "type": "email_templates.update", "id": REQUEST, "name": "New",
                "structure": { "children": [] }
            }),
            json!({ "type": "email_templates.delete", "id": REQUEST }),
            json!({ "type": "portal_pages.get", "theme_id": REQUEST, "page_type": "login" }),
            json!({
                "type": "portal_pages.put", "theme_id": REQUEST, "page_type": "login",
                "tree": []
            }),
            json!({ "type": "portal_themes.list" }),
            json!({ "type": "portal_themes.get", "theme_id": REQUEST }),
            json!({ "type": "portal_themes.create", "name": "Noel" }),
            json!({ "type": "portal_themes.update", "theme_id": REQUEST, "name": "Noel" }),
            json!({ "type": "portal_themes.delete", "theme_id": REQUEST }),
            json!({
                "type": "portal_themes.activate", "theme_id": REQUEST,
                "fill": { "login": [] }
            }),
            json!({ "type": "portal_themes.deactivate" }),
        ] {
            let port = Arc::new(FakeInstance::default());
            let mut good = payload("2026-10-24T12:05:00Z");
            good["operation"] = operation.clone();

            handler(&port).handle(event(good)).await.expect("written");

            let requests = port.requests.lock().expect("not poisoned");
            assert_eq!(requests.len(), 1);
            let stored: Value = serde_json::from_str(&requests[0].1.operation).unwrap();
            assert_eq!(stored, operation);
        }
    }

    #[tokio::test]
    async fn spec_iam_email_templates_2_an_invalid_body_never_reaches_the_port() {
        for operation in [
            json!({ "type": "email_templates.create", "name": "", "email_type": "magic_link", "mjml": "<m/>" }),
            json!({ "type": "email_templates.create", "name": "N", "email_type": "magic_link" }),
            json!({
                "type": "email_templates.create", "name": "N", "email_type": "magic_link",
                "mjml": "<m/>", "structure": {}
            }),
            json!({ "type": "email_templates.export", "id": REQUEST, "format": "pdf" }),
            json!({ "type": "email_templates.delete", "id": "nope" }),
            json!({
                "type": "portal_pages.put", "theme_id": REQUEST, "page_type": "login",
                "tree": {}
            }),
            json!({ "type": "portal_pages.get", "theme_id": REQUEST, "page_type": "nope" }),
            json!({ "type": "portal_pages.get", "page_type": "login" }),
            json!({ "type": "portal_themes.create", "name": "" }),
        ] {
            let port = Arc::new(FakeInstance::default());
            let mut bad = payload("2026-10-24T12:05:00Z");
            bad["operation"] = operation;

            let error = handler(&port)
                .handle(event(bad))
                .await
                .expect_err("invalid");

            assert!(matches!(error, GenesisError::InvalidPayload { .. }));
            assert!(port.requests.lock().expect("not poisoned").is_empty());
        }
    }

    #[tokio::test]
    async fn a_failing_write_is_an_error_so_the_action_is_retried_without_leaking_the_search() {
        let port = Arc::new(FakeInstance::default());
        *port.fail.lock().expect("not poisoned") = true;

        let error = handler(&port)
            .handle(event(payload("2026-10-24T12:05:00Z")))
            .await
            .expect_err("fails");

        assert!(!error.to_string().contains(SEARCH));
    }
}
