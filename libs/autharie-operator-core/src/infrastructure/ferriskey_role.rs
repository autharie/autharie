use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domain::agents::AgentsError;
use crate::domain::iam::result::{IamResult, RoleDetail, RolePage, RoleRef, RoleSummary};
use crate::domain::iam::{
    IamError, IamOperation, PageNumber, PageSize, Permission, RoleDescription, RoleName,
    SearchTerm, Setting,
};

use crate::infrastructure::ferriskey_agents::{Caller, failure, segment, text};
use crate::infrastructure::ferriskey_clients::next_page;
use crate::infrastructure::ferriskey_webhooks::ApiRequest;

const CLIENT_ROLE: &str = "this role belongs to a client";

fn into_error(error: AgentsError) -> IamError {
    match error {
        AgentsError::Retry { message } => IamError::Retry { message },
        AgentsError::Rejected { message } => IamError::Rejected { message },
        AgentsError::NotFound => IamError::rejected("the realm or the role was not found"),
    }
}

fn malformed() -> IamError {
    IamError::rejected("FerrisKey answered a role in a shape the operator does not know")
}

async fn send<C: Caller>(caller: &C, request: ApiRequest) -> Result<Value, IamError> {
    caller
        .call(&request)
        .await
        .map_err(|error| into_error(failure(error)))
}

fn roles_path(realm: &str) -> Result<String, IamError> {
    Ok(format!(
        "/realms/{}/roles",
        segment(realm).map_err(into_error)?
    ))
}

fn role_path(realm: &str, id: Uuid) -> Result<String, IamError> {
    Ok(format!("{}/{}", roles_path(realm)?, id.hyphenated()))
}

fn node(body: &Value) -> &Value {
    if body["data"].is_object() {
        &body["data"]
    } else {
        body
    }
}

fn is_client_role(role: &Value) -> bool {
    !role["client_id"].is_null()
}

fn summary_of(role: &Value) -> Option<RoleSummary> {
    Some(RoleSummary {
        id: text(role, "id")?.to_string(),
        name: text(role, "name")?.to_string(),
        description: text(role, "description").unwrap_or_default().to_string(),
        permissions: role["permissions"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        require_mfa: role["require_mfa"].as_bool().unwrap_or(false),
        created_at: text(role, "created_at").unwrap_or_default().to_string(),
    })
}

fn detail_of(role: &Value) -> Option<RoleDetail> {
    Some(RoleDetail {
        summary: summary_of(role)?,
        updated_at: text(role, "updated_at").unwrap_or_default().to_string(),
    })
}

fn names(permissions: &[Permission]) -> Vec<&str> {
    permissions.iter().map(Permission::as_str).collect()
}

async fn list<C: Caller>(
    caller: &C,
    realm: &str,
    page: PageNumber,
    limit: PageSize,
    search: Option<&SearchTerm>,
) -> Result<RolePage, IamError> {
    let request = ApiRequest::new(Method::GET, roles_path(realm)?)
        .query("page", page.get())
        .query("limit", limit.get());
    let request = match search {
        Some(term) => request.query("search", term.as_str()),
        None => request,
    };
    let body = send(caller, request).await?;
    let roles = body["data"].as_array().ok_or_else(malformed)?;

    Ok(RolePage {
        items: roles
            .iter()
            .filter(|role| !is_client_role(role))
            .map(|role| summary_of(role).ok_or_else(malformed))
            .collect::<Result<_, _>>()?,
        next_page: next_page(&body),
    })
}

async fn realm_role<C: Caller>(caller: &C, realm: &str, id: Uuid) -> Result<Value, IamError> {
    let body = send(caller, ApiRequest::new(Method::GET, role_path(realm, id)?)).await?;
    let role = node(&body);
    text(role, "id").ok_or_else(malformed)?;
    if is_client_role(role) {
        return Err(IamError::rejected(CLIENT_ROLE));
    }

    Ok(role.clone())
}

async fn create<C: Caller>(
    caller: &C,
    realm: &str,
    name: &RoleName,
    description: Option<&RoleDescription>,
    permissions: &[Permission],
) -> Result<RoleRef, IamError> {
    let body = send(
        caller,
        ApiRequest::new(Method::POST, roles_path(realm)?).body(json!({
            "name": name.as_str(),
            "description": description.map(RoleDescription::as_str),
            "permissions": names(permissions),
        })),
    )
    .await?;

    Ok(RoleRef {
        id: text(node(&body), "id").ok_or_else(malformed)?.to_string(),
    })
}

struct Changes<'a> {
    name: Option<&'a RoleName>,
    description: Option<&'a Setting<RoleDescription>>,
    require_mfa: Option<bool>,
    permissions: Option<&'a [Permission]>,
}

async fn update<C: Caller>(
    caller: &C,
    realm: &str,
    id: Uuid,
    changes: Changes<'_>,
) -> Result<(), IamError> {
    let current = realm_role(caller, realm, id).await?;

    if changes.name.is_some() || changes.description.is_some() || changes.require_mfa.is_some() {
        let mut put = json!({
            "description": match changes.description {
                Some(Setting::Set(description)) => json!(description.as_str()),
                Some(Setting::Clear) => Value::Null,
                None => text(&current, "description").map_or(Value::Null, |text| json!(text)),
            },
        });
        if let Some(name) = changes.name {
            put["name"] = json!(name.as_str());
        }
        if let Some(require_mfa) = changes.require_mfa {
            put["require_mfa"] = json!(require_mfa);
        }
        send(
            caller,
            ApiRequest::new(Method::PUT, role_path(realm, id)?).body(put),
        )
        .await?;
    }
    if let Some(permissions) = changes.permissions {
        send(
            caller,
            ApiRequest::new(
                Method::PATCH,
                format!("{}/permissions", role_path(realm, id)?),
            )
            .body(json!({ "permissions": names(permissions) })),
        )
        .await?;
    }

    Ok(())
}

async fn delete<C: Caller>(caller: &C, realm: &str, id: Uuid) -> Result<(), IamError> {
    realm_role(caller, realm, id).await?;
    send(
        caller,
        ApiRequest::new(Method::DELETE, role_path(realm, id)?),
    )
    .await
    .map(|_| ())
}

fn reference(id: Uuid) -> IamResult {
    IamResult::RoleRef(RoleRef {
        id: id.hyphenated().to_string(),
    })
}

pub(super) async fn run<C: Caller>(
    caller: &C,
    realm: &str,
    operation: &IamOperation,
) -> Result<IamResult, IamError> {
    match operation {
        IamOperation::RolesList {
            page,
            limit,
            search,
        } => list(caller, realm, *page, *limit, search.as_ref())
            .await
            .map(IamResult::Roles),
        IamOperation::RolesGet { id } => {
            let role = realm_role(caller, realm, *id).await?;
            detail_of(&role)
                .map(|detail| IamResult::Role(Box::new(detail)))
                .ok_or_else(malformed)
        }
        IamOperation::RolesCreate {
            name,
            description,
            permissions,
        } => create(caller, realm, name, description.as_ref(), permissions)
            .await
            .map(IamResult::RoleRef),
        IamOperation::RolesUpdate {
            id,
            name,
            description,
            require_mfa,
            permissions,
        } => {
            update(
                caller,
                realm,
                *id,
                Changes {
                    name: name.as_ref(),
                    description: description.as_ref(),
                    require_mfa: *require_mfa,
                    permissions: permissions.as_deref(),
                },
            )
            .await?;
            Ok(reference(*id))
        }
        IamOperation::RolesDelete { id } => {
            delete(caller, realm, *id).await?;
            Ok(reference(*id))
        }
        _ => Err(IamError::rejected("not a role operation")),
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;
    use std::sync::Mutex;

    use serde_json::{Value, json};

    use super::*;
    use crate::infrastructure::ferriskey_webhooks::ApiFailure;

    const ID: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a55";
    const OTHER: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a66";
    const CLIENT: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a77";

    type Logged = (Method, String, Vec<(&'static str, String)>, Option<Value>);

    struct Fake {
        log: Mutex<Vec<Logged>>,
        listed: Value,
        roles: Vec<Value>,
        failure: Option<ApiFailure>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                log: Mutex::new(Vec::new()),
                listed: json!({ "data": [], "metadata": {} }),
                roles: Vec::new(),
                failure: None,
            }
        }

        fn with_role(mut self, role: Value) -> Self {
            self.roles.push(role);
            self
        }

        fn listing(mut self, body: Value) -> Self {
            self.listed = body;
            self
        }

        fn failing(mut self, failure: ApiFailure) -> Self {
            self.failure = Some(failure);
            self
        }

        fn calls(&self) -> Vec<(String, String)> {
            self.log
                .lock()
                .unwrap()
                .iter()
                .map(|(method, path, _, _)| {
                    (
                        method.to_string(),
                        path.trim_start_matches("/realms/acme").to_string(),
                    )
                })
                .collect()
        }

        fn queries(&self) -> Vec<Vec<(&'static str, String)>> {
            self.log
                .lock()
                .unwrap()
                .iter()
                .map(|call| call.2.clone())
                .collect()
        }

        fn bodies(&self) -> Vec<Option<Value>> {
            self.log
                .lock()
                .unwrap()
                .iter()
                .map(|call| call.3.clone())
                .collect()
        }
    }

    impl Caller for Fake {
        async fn call(&self, request: &ApiRequest) -> Result<Value, ApiFailure> {
            self.log.lock().unwrap().push((
                request.method.clone(),
                request.path.clone(),
                request.query.clone(),
                request.body.clone(),
            ));
            if let Some(failure) = &self.failure {
                return Err(failure.clone());
            }
            let path = request.path.trim_start_matches("/realms/acme");
            if path == "/roles" && request.method == Method::GET {
                return Ok(self.listed.clone());
            }
            if path == "/roles" && request.method == Method::POST {
                return Ok(json!({ "data": role(OTHER, None) }));
            }
            let id = path
                .trim_start_matches("/roles/")
                .trim_end_matches("/permissions");
            match self.roles.iter().find(|role| role["id"] == id) {
                Some(found) if request.method == Method::DELETE => Ok(json!({
                    "message": "deleted", "realm_name": "acme", "role_id": found["id"]
                })),
                Some(found) => Ok(json!({ "data": found })),
                None => Err(ApiFailure::Rejected {
                    status: 404,
                    message: "not found".to_string(),
                }),
            }
        }
    }

    fn role(id: &str, client: Option<&str>) -> Value {
        json!({
            "id": id,
            "name": "Auditor",
            "description": "Reads",
            "permissions": ["audit:read", "audit:export"],
            "require_mfa": true,
            "client_id": client,
            "realm_id": "realm-1",
            "created_at": "2026-10-23T10:00:00Z",
            "updated_at": "2026-10-24T10:00:00Z"
        })
    }

    fn op(body: Value) -> IamOperation {
        IamOperation::from_str(body.to_string().as_str()).unwrap()
    }

    fn out(result: &IamResult) -> Value {
        serde_json::from_slice(&result.to_json().unwrap()).unwrap()
    }

    #[tokio::test]
    async fn spec_iam_roles_4_a_list_asks_one_page_and_answers_the_summaries() {
        let fake = Fake::new().listing(json!({
            "data": [
                role(ID, None),
                { "id": OTHER, "name": "Bare", "description": null, "permissions": [],
                  "require_mfa": false, "created_at": "2026-10-22T10:00:00Z",
                  "updated_at": "2026-10-22T10:00:00Z" }
            ],
            "metadata": { "page": 2, "limit": 10, "next_page": 3 }
        }));

        let result = run(
            &fake,
            "acme",
            &op(json!({ "type": "roles.list", "page": 2, "limit": 10, "search": " aud " })),
        )
        .await
        .unwrap();

        assert_eq!(fake.calls(), [("GET".to_string(), "/roles".to_string())]);
        assert_eq!(
            fake.queries()[0],
            [
                ("page", "2".to_string()),
                ("limit", "10".to_string()),
                ("search", "aud".to_string())
            ]
        );
        assert_eq!(
            out(&result),
            json!({
                "items": [
                    {
                        "id": ID, "name": "Auditor", "description": "Reads",
                        "permissions": ["audit:read", "audit:export"], "require_mfa": true,
                        "created_at": "2026-10-23T10:00:00Z"
                    },
                    {
                        "id": OTHER, "name": "Bare", "description": "", "permissions": [],
                        "require_mfa": false, "created_at": "2026-10-22T10:00:00Z"
                    }
                ],
                "next_page": 3
            })
        );
    }

    #[tokio::test]
    async fn spec_iam_roles_5_a_list_leaves_client_roles_out_and_keeps_ferriskeys_next_page() {
        let fake = Fake::new().listing(json!({
            "data": [role(CLIENT, Some(ID)), role(OTHER, None)],
            "metadata": { "next_page": 2 }
        }));
        let only_client = Fake::new().listing(json!({
            "data": [role(CLIENT, Some(ID))],
            "metadata": { "next_page": 2 }
        }));
        let last = Fake::new().listing(json!({ "data": [role(OTHER, None)], "metadata": {} }));

        let result = run(&fake, "acme", &op(json!({ "type": "roles.list" })))
            .await
            .unwrap();
        let empty = run(&only_client, "acme", &op(json!({ "type": "roles.list" })))
            .await
            .unwrap();
        let end = run(&last, "acme", &op(json!({ "type": "roles.list" })))
            .await
            .unwrap();

        assert_eq!(out(&result)["items"].as_array().unwrap().len(), 1);
        assert_eq!(out(&result)["items"][0]["id"], OTHER);
        assert_eq!(out(&result)["next_page"], 2);
        assert_eq!(out(&empty), json!({ "items": [], "next_page": 2 }));
        assert!(out(&end).get("next_page").is_none());
        assert_eq!(
            fake.queries()[0],
            [("page", "1".to_string()), ("limit", "25".to_string())]
        );
    }

    #[tokio::test]
    async fn spec_iam_roles_4_a_get_reads_one_role_and_answers_the_detail() {
        let fake = Fake::new().with_role(role(ID, None));

        let result = run(&fake, "acme", &op(json!({ "type": "roles.get", "id": ID })))
            .await
            .unwrap();

        assert_eq!(fake.calls(), [("GET".to_string(), format!("/roles/{ID}"))]);
        assert_eq!(
            out(&result),
            json!({
                "id": ID, "name": "Auditor", "description": "Reads",
                "permissions": ["audit:read", "audit:export"], "require_mfa": true,
                "created_at": "2026-10-23T10:00:00Z", "updated_at": "2026-10-24T10:00:00Z"
            })
        );
    }

    #[tokio::test]
    async fn spec_iam_roles_5_a_client_role_is_neither_read_nor_changed() {
        for body in [
            json!({ "type": "roles.get", "id": ID }),
            json!({ "type": "roles.update", "id": ID, "name": "New" }),
            json!({ "type": "roles.update", "id": ID, "permissions": ["a"] }),
            json!({ "type": "roles.delete", "id": ID }),
        ] {
            let fake = Fake::new().with_role(role(ID, Some(CLIENT)));

            let error = run(&fake, "acme", &op(body.clone())).await.unwrap_err();

            assert_eq!(
                error,
                IamError::rejected("this role belongs to a client"),
                "{body}"
            );
            assert_eq!(
                fake.calls(),
                [("GET".to_string(), format!("/roles/{ID}"))],
                "{body}"
            );
        }
    }

    #[tokio::test]
    async fn spec_iam_roles_4_a_create_posts_the_role_and_answers_its_id() {
        let fake = Fake::new();

        let full = run(
            &fake,
            "acme",
            &op(json!({
                "type": "roles.create", "name": "Auditor", "description": "Reads",
                "permissions": ["audit:read"]
            })),
        )
        .await
        .unwrap();
        let bare = run(
            &fake,
            "acme",
            &op(json!({ "type": "roles.create", "name": "Bare" })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [
                ("POST".to_string(), "/roles".to_string()),
                ("POST".to_string(), "/roles".to_string())
            ]
        );
        assert_eq!(
            fake.bodies(),
            [
                Some(json!({
                    "name": "Auditor", "description": "Reads", "permissions": ["audit:read"]
                })),
                Some(json!({ "name": "Bare", "description": null, "permissions": [] }))
            ]
        );
        assert_eq!(out(&full), json!({ "id": OTHER }));
        assert_eq!(out(&bare), json!({ "id": OTHER }));
    }

    #[tokio::test]
    async fn spec_iam_roles_4_an_update_reads_then_puts_then_patches_the_permissions() {
        let fake = Fake::new().with_role(role(ID, None));

        let result = run(
            &fake,
            "acme",
            &op(json!({
                "type": "roles.update", "id": ID, "name": "New", "description": "Other",
                "require_mfa": false, "permissions": ["b"]
            })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [
                ("GET".to_string(), format!("/roles/{ID}")),
                ("PUT".to_string(), format!("/roles/{ID}")),
                ("PATCH".to_string(), format!("/roles/{ID}/permissions"))
            ]
        );
        assert_eq!(
            fake.bodies(),
            [
                None,
                Some(json!({ "name": "New", "description": "Other", "require_mfa": false })),
                Some(json!({ "permissions": ["b"] }))
            ]
        );
        assert_eq!(out(&result), json!({ "id": ID }));
    }

    #[tokio::test]
    async fn spec_iam_roles_4_a_put_never_loses_the_description_it_was_not_asked_to_change() {
        let fake = Fake::new().with_role(role(ID, None));
        let clear = Fake::new().with_role(role(ID, None));

        run(
            &fake,
            "acme",
            &op(json!({ "type": "roles.update", "id": ID, "require_mfa": true })),
        )
        .await
        .unwrap();
        run(
            &clear,
            "acme",
            &op(json!({ "type": "roles.update", "id": ID, "description": null })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.bodies()[1],
            Some(json!({ "description": "Reads", "require_mfa": true }))
        );
        assert_eq!(clear.bodies()[1], Some(json!({ "description": null })));
        assert_eq!(fake.calls().len(), 2);
    }

    #[tokio::test]
    async fn spec_iam_roles_6_an_update_of_the_permissions_alone_is_one_get_and_one_patch() {
        let fake = Fake::new().with_role(role(ID, None));
        let empty = Fake::new().with_role(role(ID, None));

        run(
            &fake,
            "acme",
            &op(json!({ "type": "roles.update", "id": ID, "permissions": ["a", "b"] })),
        )
        .await
        .unwrap();
        run(
            &empty,
            "acme",
            &op(json!({ "type": "roles.update", "id": ID, "permissions": [] })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [
                ("GET".to_string(), format!("/roles/{ID}")),
                ("PATCH".to_string(), format!("/roles/{ID}/permissions"))
            ]
        );
        assert_eq!(fake.bodies()[1], Some(json!({ "permissions": ["a", "b"] })));
        assert_eq!(empty.bodies()[1], Some(json!({ "permissions": [] })));
    }

    #[tokio::test]
    async fn spec_iam_roles_4_a_delete_reads_then_deletes_and_answers_the_id() {
        let fake = Fake::new().with_role(role(ID, None));

        let result = run(
            &fake,
            "acme",
            &op(json!({ "type": "roles.delete", "id": ID })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            [
                ("GET".to_string(), format!("/roles/{ID}")),
                ("DELETE".to_string(), format!("/roles/{ID}"))
            ]
        );
        assert_eq!(out(&result), json!({ "id": ID }));
    }

    #[tokio::test]
    async fn spec_iam_roles_4_a_failure_keeps_its_meaning() {
        let body = op(json!({ "type": "roles.get", "id": ID }));
        let not_found = Fake::new().failing(ApiFailure::Rejected {
            status: 404,
            message: "gone".to_string(),
        });
        let conflict = Fake::new().failing(ApiFailure::Rejected {
            status: 409,
            message: "the role name is taken".to_string(),
        });
        let bad = Fake::new().failing(ApiFailure::Rejected {
            status: 400,
            message: "unknown permission".to_string(),
        });
        let down = Fake::new().failing(ApiFailure::Retry("FerrisKey is down".to_string()));
        let denied = Fake::new().failing(ApiFailure::Unauthorized);

        assert_eq!(
            run(&not_found, "acme", &body).await.unwrap_err(),
            IamError::rejected("the realm or the role was not found")
        );
        assert_eq!(
            run(&conflict, "acme", &body).await.unwrap_err(),
            IamError::rejected("the role name is taken")
        );
        assert_eq!(
            run(&bad, "acme", &body).await.unwrap_err(),
            IamError::rejected("unknown permission")
        );
        assert!(run(&down, "acme", &body).await.unwrap_err().is_retry());
        assert!(run(&denied, "acme", &body).await.unwrap_err().is_retry());
    }

    #[tokio::test]
    async fn spec_iam_roles_4_a_realm_that_is_not_a_segment_makes_no_call() {
        let fake = Fake::new();

        let error = run(&fake, "a/b", &op(json!({ "type": "roles.list" })))
            .await
            .unwrap_err();

        assert!(!error.is_retry());
        assert!(fake.calls().is_empty());
    }

    #[tokio::test]
    async fn spec_iam_roles_4_an_answer_in_an_unknown_shape_is_rejected() {
        let fake = Fake::new().with_role(json!({ "id": ID }));

        let error = run(&fake, "acme", &op(json!({ "type": "roles.get", "id": ID })))
            .await
            .unwrap_err();

        assert!(!error.is_retry());
    }
}
