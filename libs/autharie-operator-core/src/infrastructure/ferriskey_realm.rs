use reqwest::Method;
use serde_json::json;

use crate::domain::agents::AgentsError;
use crate::domain::iam::result::RealmCreated;
use crate::domain::iam::{DisplayName, RealmName};

use super::ferriskey_admin_access::ADMIN_REALM;
use super::ferriskey_agents::{Caller, failure, id_of, segment, send};
use super::ferriskey_webhooks::{ApiFailure, ApiRequest};

fn create_request(name: &RealmName) -> ApiRequest {
    ApiRequest::new(Method::POST, "/realms".to_string()).body(json!({ "name": name.as_str() }))
}

fn display_name_request(
    name: &RealmName,
    display: &DisplayName,
) -> Result<ApiRequest, AgentsError> {
    Ok(
        ApiRequest::new(Method::PUT, format!("/realms/{}", segment(name.as_str())?))
            .body(json!({ "name": name.as_str(), "display_name": display.as_str() })),
    )
}

pub(super) async fn create<C: Caller>(
    caller: &C,
    realm: &str,
    name: &RealmName,
    display_name: Option<&DisplayName>,
) -> Result<RealmCreated, AgentsError> {
    if realm != ADMIN_REALM {
        return Err(AgentsError::Rejected {
            message: format!("a realm is created from the realm '{ADMIN_REALM}' only"),
        });
    }

    let created = match caller.call(&create_request(name)).await {
        Ok(body) => body,
        Err(ApiFailure::Rejected { status: 409, .. }) => {
            return Err(AgentsError::Rejected {
                message: format!("a realm named {} already exists", name.as_str()),
            });
        }
        Err(other) => return Err(failure(other)),
    };
    let id = id_of(&created, "a realm")?;

    if let Some(display) = display_name {
        send(caller, display_name_request(name, display)?).await?;
    }

    Ok(RealmCreated {
        name: name.as_str().to_string(),
        id,
    })
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;
    use std::sync::Mutex;

    use serde_json::{Value, json};

    use super::*;

    type Logged = (Method, String, Option<Value>);

    struct World {
        log: Mutex<Vec<Logged>>,
        create: fn() -> Result<Value, ApiFailure>,
        rename: fn() -> Result<Value, ApiFailure>,
    }

    impl World {
        fn new() -> Self {
            Self {
                log: Mutex::new(Vec::new()),
                create: || Ok(json!({ "id": "r-1", "name": "partners" })),
                rename: || Ok(json!({ "data": { "name": "partners" } })),
            }
        }

        fn calls(&self) -> Vec<Logged> {
            self.log.lock().expect("not poisoned").clone()
        }
    }

    impl Caller for World {
        async fn call(&self, request: &ApiRequest) -> Result<Value, ApiFailure> {
            self.log.lock().expect("not poisoned").push((
                request.method.clone(),
                request.path.clone(),
                request.body.clone(),
            ));
            if request.method == Method::POST {
                (self.create)()
            } else {
                (self.rename)()
            }
        }
    }

    fn name() -> RealmName {
        RealmName::parse("partners").expect("a name")
    }

    fn display() -> DisplayName {
        let raw = r#"{"type":"realms.create","name":"x","display_name":"Acme Santé"}"#;
        match crate::domain::iam::IamOperation::from_str(raw) {
            Ok(crate::domain::iam::IamOperation::RealmsCreate {
                display_name: Some(display),
                ..
            }) => display,
            _ => panic!("a display name"),
        }
    }

    #[tokio::test]
    async fn spec_realms_create_r8_a_realm_without_a_display_name_is_one_post_and_answers_its_id() {
        let world = World::new();

        let created = create(&world, "master", &name(), None)
            .await
            .expect("created");

        assert_eq!(
            created,
            RealmCreated {
                name: "partners".to_string(),
                id: "r-1".to_string()
            }
        );
        assert_eq!(
            world.calls(),
            vec![(
                Method::POST,
                "/realms".to_string(),
                Some(json!({ "name": "partners" }))
            )]
        );
    }

    #[tokio::test]
    async fn spec_realms_create_r8_a_display_name_is_set_with_a_put_after_the_post() {
        let world = World::new();

        create(&world, "master", &name(), Some(&display()))
            .await
            .expect("created");

        let calls = world.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].0, Method::PUT);
        assert_eq!(calls[1].1, "/realms/partners");
        assert_eq!(
            calls[1].2,
            Some(json!({ "name": "partners", "display_name": "Acme Santé" }))
        );
    }

    #[tokio::test]
    async fn spec_realms_create_r9_a_409_is_rejected_and_nothing_else_is_called() {
        let mut world = World::new();
        world.create = || {
            Err(ApiFailure::Rejected {
                status: 409,
                message: "realm_already_exists".to_string(),
            })
        };

        let refused = create(&world, "master", &name(), Some(&display()))
            .await
            .unwrap_err();

        assert_eq!(
            refused,
            AgentsError::Rejected {
                message: "a realm named partners already exists".to_string()
            }
        );
        assert_eq!(world.calls().len(), 1);
    }

    #[tokio::test]
    async fn spec_realms_create_r9_a_server_error_or_a_network_error_stays_a_retry() {
        for failing in [
            (|| Err(ApiFailure::Retry("unreachable".to_string())))
                as fn() -> Result<Value, ApiFailure>,
            || Err(ApiFailure::Unauthorized),
        ] {
            let mut world = World::new();
            world.create = failing;

            let error = create(&world, "master", &name(), None).await.unwrap_err();

            assert!(matches!(error, AgentsError::Retry { .. }));
        }
    }

    #[tokio::test]
    async fn spec_realms_create_r9_a_failing_display_name_put_is_reported_not_swallowed() {
        let mut world = World::new();
        world.rename = || Err(ApiFailure::Retry("unreachable".to_string()));

        let error = create(&world, "master", &name(), Some(&display()))
            .await
            .unwrap_err();

        assert!(matches!(error, AgentsError::Retry { .. }));
    }

    #[tokio::test]
    async fn a_realm_is_created_from_master_only_and_nothing_is_called_otherwise() {
        let world = World::new();

        let refused = create(&world, "customers", &name(), None)
            .await
            .unwrap_err();

        assert!(matches!(refused, AgentsError::Rejected { .. }));
        assert!(world.calls().is_empty());
    }

    #[tokio::test]
    async fn an_answer_without_an_id_is_not_a_created_realm() {
        let mut world = World::new();
        world.create = || Ok(json!({ "name": "partners" }));

        assert!(create(&world, "master", &name(), None).await.is_err());
    }
}
