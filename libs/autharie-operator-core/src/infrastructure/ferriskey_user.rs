use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domain::agents::AgentsError;
use crate::domain::iam::result::{
    IamResult, PasswordReset, SessionsRevoked, UserCreated, UserDetail, UserPage, UserRef,
    UserSession, UserSummary,
};
use crate::domain::iam::{
    DisplayName, IamError, IamOperation, MAX_PAGE_SIZE, PageNumber, PageSize, SearchTerm, UserEmail,
};

use super::ferriskey_admin_user::temporary_password;
use super::ferriskey_agents::{Caller, id_of, items, segment, send, text};
use super::ferriskey_clients::next_page;
use super::ferriskey_webhooks::ApiRequest;

const SESSION_PAGES: u32 = 20;

fn into_error(error: AgentsError) -> IamError {
    match error {
        AgentsError::Retry { message } => IamError::Retry { message },
        AgentsError::Rejected { message } => IamError::Rejected { message },
        AgentsError::NotFound => IamError::rejected("the realm or the user was not found"),
    }
}

fn malformed() -> IamError {
    IamError::rejected("FerrisKey answered a user in a shape the operator does not know")
}

fn users_path(realm: &str) -> Result<String, IamError> {
    Ok(format!(
        "/realms/{}/users",
        segment(realm).map_err(into_error)?
    ))
}

fn user_path(realm: &str, id: Uuid) -> Result<String, IamError> {
    Ok(format!("{}/{}", users_path(realm)?, id.hyphenated()))
}

pub fn list_request(
    realm: &str,
    page: PageNumber,
    limit: PageSize,
    search: Option<&SearchTerm>,
) -> Result<ApiRequest, IamError> {
    let request = ApiRequest::new(Method::GET, users_path(realm)?)
        .query("page", page.get())
        .query("limit", limit.get())
        .query("order_by", "created_at")
        .query("order", "desc");

    Ok(match search {
        Some(term) => request.query("search", term.as_str()),
        None => request,
    })
}

fn get_request(realm: &str, id: Uuid) -> Result<ApiRequest, IamError> {
    Ok(ApiRequest::new(Method::GET, user_path(realm, id)?))
}

fn sessions_request(realm: &str, id: Uuid, page: Option<u32>) -> Result<ApiRequest, IamError> {
    let request = ApiRequest::new(Method::GET, format!("{}/sessions", user_path(realm, id)?))
        .query("limit", MAX_PAGE_SIZE);

    Ok(match page {
        Some(page) => request.query("page", page),
        None => request,
    })
}

fn create_request(
    realm: &str,
    email: &UserEmail,
    firstname: Option<&DisplayName>,
    lastname: Option<&DisplayName>,
) -> Result<ApiRequest, IamError> {
    let mut body = json!({
        "username": email.as_str(),
        "email": email.as_str(),
        "email_verified": false,
    });
    if let Some(name) = firstname {
        body["firstname"] = json!(name.as_str());
    }
    if let Some(name) = lastname {
        body["lastname"] = json!(name.as_str());
    }

    Ok(ApiRequest::new(Method::POST, users_path(realm)?).body(body))
}

fn set_enabled_request(realm: &str, id: Uuid, enabled: bool) -> Result<ApiRequest, IamError> {
    Ok(ApiRequest::new(Method::PUT, user_path(realm, id)?).body(json!({ "enabled": enabled })))
}

fn reset_password_request(realm: &str, id: Uuid, password: &str) -> Result<ApiRequest, IamError> {
    Ok(ApiRequest::new(
        Method::PUT,
        format!("{}/reset-password", user_path(realm, id)?),
    )
    .body(json!({
        "value": password,
        "temporary": true,
        "credential_type": "password",
    })))
}

fn unlock_request(realm: &str, id: Uuid) -> Result<ApiRequest, IamError> {
    Ok(ApiRequest::new(
        Method::POST,
        format!("{}/unlock", user_path(realm, id)?),
    ))
}

fn delete_request(realm: &str, id: Uuid) -> Result<ApiRequest, IamError> {
    Ok(ApiRequest::new(Method::DELETE, user_path(realm, id)?))
}

fn delete_session_request(realm: &str, id: Uuid, session: &str) -> Result<ApiRequest, IamError> {
    Ok(ApiRequest::new(
        Method::DELETE,
        format!(
            "{}/sessions/{}",
            user_path(realm, id)?,
            segment(session).map_err(into_error)?
        ),
    ))
}

fn owned(value: &Value, key: &str) -> String {
    text(value, key).unwrap_or_default().to_string()
}

fn summary_of(value: &Value) -> Option<UserSummary> {
    Some(UserSummary {
        id: text(value, "id")?.to_string(),
        username: owned(value, "username"),
        email: owned(value, "email"),
        firstname: owned(value, "firstname"),
        lastname: owned(value, "lastname"),
        enabled: value["enabled"].as_bool().unwrap_or(false),
        email_verified: value["email_verified"].as_bool().unwrap_or(false),
        created_at: owned(value, "created_at"),
    })
}

fn session_of(value: &Value) -> UserSession {
    UserSession {
        id: owned(value, "id"),
        ip_address: owned(value, "ip_address"),
        user_agent: owned(value, "user_agent"),
        created_at: owned(value, "created_at"),
        last_seen_at: owned(value, "last_seen_at"),
    }
}

fn user_in(body: &Value) -> &Value {
    if body["data"].is_object() {
        &body["data"]
    } else {
        body
    }
}

fn required_actions(value: &Value) -> Vec<String> {
    value["required_actions"]
        .as_array()
        .map(|actions| {
            actions
                .iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn page_of(body: &Value) -> Result<UserPage, IamError> {
    let list = body["data"].as_array().ok_or_else(malformed)?;

    Ok(UserPage {
        items: list
            .iter()
            .map(|item| summary_of(item).ok_or_else(malformed))
            .collect::<Result<_, _>>()?,
        next_page: next_page(body),
    })
}

async fn get<C: Caller>(caller: &C, realm: &str, id: Uuid) -> Result<UserDetail, IamError> {
    let body = send(caller, get_request(realm, id)?)
        .await
        .map_err(into_error)?;
    let user = user_in(&body);
    let summary = summary_of(user).ok_or_else(malformed)?;
    let sessions = send(caller, sessions_request(realm, id, None)?)
        .await
        .map_err(into_error)?;

    Ok(UserDetail {
        summary,
        required_actions: required_actions(user),
        sessions: items(&sessions).into_iter().map(session_of).collect(),
    })
}

async fn set_password<C: Caller>(caller: &C, realm: &str, id: Uuid) -> Result<String, IamError> {
    let password = temporary_password();
    send(caller, reset_password_request(realm, id, &password)?)
        .await
        .map_err(into_error)?;
    Ok(password)
}

const NO_PASSWORD_MESSAGE: &str = "The user was created but its temporary password could not be set. Find the user in the list and use Reset password.";

async fn create<C: Caller>(
    caller: &C,
    realm: &str,
    email: &UserEmail,
    firstname: Option<&DisplayName>,
    lastname: Option<&DisplayName>,
) -> Result<UserCreated, IamError> {
    let body = send(caller, create_request(realm, email, firstname, lastname)?)
        .await
        .map_err(into_error)?;
    let id = id_of(&body, "a user").map_err(into_error)?;
    let uuid = Uuid::parse_str(&id).map_err(|_| malformed())?;
    let temporary_password = set_password(caller, realm, uuid)
        .await
        .map_err(|_| IamError::rejected(NO_PASSWORD_MESSAGE))?;

    Ok(UserCreated {
        id,
        username: email.as_str().to_string(),
        temporary_password,
    })
}

async fn revoke_sessions<C: Caller>(
    caller: &C,
    realm: &str,
    id: Uuid,
) -> Result<SessionsRevoked, IamError> {
    let mut sessions = Vec::new();
    let mut page = 1;

    for _ in 0..SESSION_PAGES {
        let body = send(caller, sessions_request(realm, id, Some(page))?)
            .await
            .map_err(into_error)?;
        sessions.extend(
            items(&body)
                .into_iter()
                .filter_map(|session| text(session, "id").map(ToOwned::to_owned)),
        );
        match next_page(&body) {
            Some(next) if next > page => page = next,
            _ => break,
        }
    }

    let mut revoked = 0;
    for session in &sessions {
        send(caller, delete_session_request(realm, id, session)?)
            .await
            .map_err(into_error)?;
        revoked += 1;
    }

    Ok(SessionsRevoked {
        id: id.hyphenated().to_string(),
        revoked,
    })
}

fn reference(id: Uuid) -> IamResult {
    IamResult::UserRef(UserRef {
        id: id.hyphenated().to_string(),
    })
}

pub(super) async fn run<C: Caller>(
    caller: &C,
    realm: &str,
    operation: &IamOperation,
) -> Result<IamResult, IamError> {
    match operation {
        IamOperation::UsersList {
            page,
            limit,
            search,
        } => {
            let body = send(caller, list_request(realm, *page, *limit, search.as_ref())?)
                .await
                .map_err(into_error)?;
            page_of(&body).map(IamResult::Users)
        }
        IamOperation::UsersGet { id } => get(caller, realm, *id)
            .await
            .map(|detail| IamResult::User(Box::new(detail))),
        IamOperation::UsersCreate {
            email,
            firstname,
            lastname,
        } => create(caller, realm, email, firstname.as_ref(), lastname.as_ref())
            .await
            .map(IamResult::UserCreated),
        IamOperation::UsersSetEnabled { id, enabled } => {
            send(caller, set_enabled_request(realm, *id, *enabled)?)
                .await
                .map_err(into_error)?;
            Ok(reference(*id))
        }
        IamOperation::UsersResetPassword { id } => {
            let temporary_password = set_password(caller, realm, *id).await?;
            Ok(IamResult::PasswordReset(PasswordReset {
                id: id.hyphenated().to_string(),
                temporary_password,
            }))
        }
        IamOperation::UsersUnlock { id } => {
            send(caller, unlock_request(realm, *id)?)
                .await
                .map_err(into_error)?;
            Ok(reference(*id))
        }
        IamOperation::UsersRevokeSessions { id } => revoke_sessions(caller, realm, *id)
            .await
            .map(IamResult::SessionsRevoked),
        IamOperation::UsersDelete { id } => {
            send(caller, delete_request(realm, *id)?)
                .await
                .map_err(into_error)?;
            Ok(reference(*id))
        }
        _ => Err(IamError::rejected("not a user operation")),
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;
    use std::sync::Mutex;

    use super::super::ferriskey_webhooks::ApiFailure;
    use super::*;

    const ID: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a33";

    type Logged = (Method, String, Vec<(&'static str, String)>, Option<Value>);
    type Answer = Box<dyn Fn(&ApiRequest) -> Result<Value, ApiFailure> + Send + Sync>;

    struct Recorded {
        log: Mutex<Vec<Logged>>,
        answer: Answer,
    }

    impl Recorded {
        fn answering(
            answer: impl Fn(&ApiRequest) -> Result<Value, ApiFailure> + Send + Sync + 'static,
        ) -> Self {
            Self {
                log: Mutex::new(Vec::new()),
                answer: Box::new(answer),
            }
        }

        fn calls(&self) -> Vec<Logged> {
            self.log.lock().expect("not poisoned").clone()
        }
    }

    impl Caller for Recorded {
        async fn call(&self, request: &ApiRequest) -> Result<Value, ApiFailure> {
            self.log.lock().expect("not poisoned").push((
                request.method.clone(),
                request.path.clone(),
                request.query.clone(),
                request.body.clone(),
            ));
            (self.answer)(request)
        }
    }

    fn operation(body: Value) -> IamOperation {
        IamOperation::from_str(body.to_string().as_str()).unwrap()
    }

    fn on(kind: &str) -> IamOperation {
        operation(json!({ "type": format!("users.{kind}"), "id": ID }))
    }

    fn user() -> Value {
        json!({
            "id": ID,
            "username": "alice@acme.test",
            "email": "alice@acme.test",
            "firstname": null,
            "lastname": "Martin",
            "enabled": true,
            "email_verified": null,
            "created_at": "2026-10-23T10:00:00Z",
            "required_actions": ["UPDATE_PASSWORD", null]
        })
    }

    fn not_found() -> ApiFailure {
        ApiFailure::Rejected {
            status: 404,
            message: "FerrisKey answered 404".to_string(),
        }
    }

    #[test]
    fn a_list_is_newest_first_bounded_and_searchable() {
        let IamOperation::UsersList {
            page,
            limit,
            search,
        } = operation(json!({ "type": "users.list", "page": 2, "limit": 500, "search": "al" }))
        else {
            panic!("a list");
        };

        let request = list_request("acme", page, limit, search.as_ref()).unwrap();

        assert_eq!(request.method, Method::GET);
        assert_eq!(request.path, "/realms/acme/users");
        assert_eq!(
            request.query,
            vec![
                ("page", "2".to_string()),
                ("limit", "50".to_string()),
                ("order_by", "created_at".to_string()),
                ("order", "desc".to_string()),
                ("search", "al".to_string()),
            ]
        );
        assert_eq!(request.body, None);
    }

    #[test]
    fn a_realm_that_could_change_the_path_never_reaches_it() {
        for realm in ["", "..", "a/b", "a?b", "a b"] {
            assert!(
                list_request(realm, PageNumber::clamped(1), PageSize::clamped(1), None).is_err()
            );
            assert!(get_request(realm, Uuid::nil()).is_err());
            assert!(delete_request(realm, Uuid::nil()).is_err());
        }
    }

    #[test]
    fn a_session_id_that_could_change_the_path_is_refused() {
        for session in ["", "..", "a/b", "a?b", "../x"] {
            assert!(delete_session_request("acme", Uuid::nil(), session).is_err());
        }
    }

    #[tokio::test]
    async fn a_page_maps_users_and_turns_nulls_into_empty_strings() {
        let caller = Recorded::answering(|_| {
            Ok(json!({ "data": [user()], "metadata": { "next_page": 3 } }))
        });

        let IamResult::Users(page) =
            run(&caller, "acme", &operation(json!({ "type": "users.list" })))
                .await
                .unwrap()
        else {
            panic!("a page");
        };

        assert_eq!(page.next_page, Some(3));
        assert_eq!(page.items[0].firstname, "");
        assert_eq!(page.items[0].lastname, "Martin");
        assert!(page.items[0].enabled);
        assert!(!page.items[0].email_verified);
        assert_eq!(caller.calls().len(), 1);
    }

    #[tokio::test]
    async fn an_answer_in_an_unknown_shape_is_refused() {
        let caller = Recorded::answering(|_| Ok(json!({ "unexpected": true })));

        for body in [
            json!({ "type": "users.list" }),
            json!({ "type": "users.get", "id": ID }),
        ] {
            assert!(matches!(
                run(&caller, "acme", &operation(body)).await,
                Err(IamError::Rejected { .. })
            ));
        }
    }

    #[tokio::test]
    async fn a_get_reads_the_user_then_fifty_sessions() {
        let caller = Recorded::answering(|request| {
            if request.path.ends_with("/sessions") {
                Ok(json!({ "data": [
                    { "id": "s1", "ip_address": "10.0.0.1", "user_agent": null,
                      "created_at": "c", "last_seen_at": null }
                ], "metadata": {} }))
            } else {
                Ok(json!({ "data": user() }))
            }
        });

        let IamResult::User(detail) = run(&caller, "acme", &on("get")).await.unwrap() else {
            panic!("a user");
        };

        let calls = caller.calls();
        assert_eq!(calls[0].0, Method::GET);
        assert_eq!(calls[0].1, format!("/realms/acme/users/{ID}"));
        assert_eq!(calls[1].1, format!("/realms/acme/users/{ID}/sessions"));
        assert_eq!(calls[1].2, vec![("limit", "50".to_string())]);
        assert_eq!(detail.required_actions, ["UPDATE_PASSWORD"]);
        assert_eq!(detail.sessions.len(), 1);
        assert_eq!(detail.sessions[0].user_agent, "");
        assert_eq!(detail.sessions[0].last_seen_at, "");
        assert_eq!(detail.sessions[0].ip_address, "10.0.0.1");
    }

    #[tokio::test]
    async fn a_create_posts_the_user_then_sets_the_temporary_password_it_returns() {
        let caller = Recorded::answering(|request| {
            if request.method == Method::POST {
                Ok(json!({ "data": user() }))
            } else {
                Ok(json!({}))
            }
        });

        let IamResult::UserCreated(created) = run(
            &caller,
            "acme",
            &operation(json!({
                "type": "users.create", "email": "alice@acme.test", "firstname": "Alice"
            })),
        )
        .await
        .unwrap() else {
            panic!("created");
        };

        let calls = caller.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, Method::POST);
        assert_eq!(calls[0].1, "/realms/acme/users");
        assert_eq!(
            calls[0].3,
            Some(json!({
                "username": "alice@acme.test", "email": "alice@acme.test",
                "email_verified": false, "firstname": "Alice"
            }))
        );
        assert_eq!(calls[1].0, Method::PUT);
        assert_eq!(
            calls[1].1,
            format!("/realms/acme/users/{ID}/reset-password")
        );
        let body = calls[1].3.clone().unwrap();
        assert_eq!(body["value"], created.temporary_password.as_str());
        assert_eq!(body["temporary"], true);
        assert_eq!(body["credential_type"], "password");
        assert_eq!(created.id, ID);
        assert_eq!(created.username, "alice@acme.test");
    }

    #[tokio::test]
    async fn a_create_whose_password_fails_says_so_and_is_never_retried() {
        let caller = Recorded::answering(|request| {
            if request.method == Method::POST {
                Ok(json!({ "data": user() }))
            } else {
                Err(ApiFailure::Retry("FerrisKey is unreachable".to_string()))
            }
        });

        let error = run(
            &caller,
            "acme",
            &operation(json!({ "type": "users.create", "email": "alice@acme.test" })),
        )
        .await
        .unwrap_err();

        assert!(!error.is_retry());
        assert!(error.message().contains("Reset password"));
        assert_eq!(caller.calls().len(), 2);
    }

    #[tokio::test]
    async fn a_create_whose_user_has_no_usable_id_sets_no_password() {
        let caller = Recorded::answering(|_| Ok(json!({ "data": { "id": "../x" } })));

        let refused = run(
            &caller,
            "acme",
            &operation(json!({ "type": "users.create", "email": "a@b.test" })),
        )
        .await;

        assert!(refused.is_err());
        assert_eq!(caller.calls().len(), 1);
    }

    #[tokio::test]
    async fn set_enabled_puts_the_flag() {
        let caller = Recorded::answering(|_| Ok(json!({})));

        let result = run(
            &caller,
            "acme",
            &operation(json!({ "type": "users.set_enabled", "id": ID, "enabled": false })),
        )
        .await
        .unwrap();

        let calls = caller.calls();
        assert_eq!(calls[0].0, Method::PUT);
        assert_eq!(calls[0].1, format!("/realms/acme/users/{ID}"));
        assert_eq!(calls[0].3, Some(json!({ "enabled": false })));
        assert_eq!(result, IamResult::UserRef(UserRef { id: ID.to_string() }));
    }

    #[tokio::test]
    async fn a_reset_sets_a_new_temporary_password_and_returns_it() {
        let caller = Recorded::answering(|_| Ok(json!({})));

        let IamResult::PasswordReset(reset) =
            run(&caller, "acme", &on("reset_password")).await.unwrap()
        else {
            panic!("a reset");
        };

        let calls = caller.calls();
        assert_eq!(calls[0].0, Method::PUT);
        assert_eq!(
            calls[0].1,
            format!("/realms/acme/users/{ID}/reset-password")
        );
        assert_eq!(
            calls[0].3.as_ref().unwrap()["value"],
            reset.temporary_password.as_str()
        );
        assert_eq!(reset.id, ID);
    }

    #[tokio::test]
    async fn unlock_posts_and_delete_deletes() {
        let caller = Recorded::answering(|_| Ok(Value::Null));

        let unlocked = run(&caller, "acme", &on("unlock")).await.unwrap();
        let deleted = run(&caller, "acme", &on("delete")).await.unwrap();

        let calls = caller.calls();
        assert_eq!(calls[0].0, Method::POST);
        assert_eq!(calls[0].1, format!("/realms/acme/users/{ID}/unlock"));
        assert_eq!(calls[1].0, Method::DELETE);
        assert_eq!(calls[1].1, format!("/realms/acme/users/{ID}"));
        assert_eq!(unlocked, IamResult::UserRef(UserRef { id: ID.to_string() }));
        assert_eq!(deleted, IamResult::UserRef(UserRef { id: ID.to_string() }));
    }

    #[tokio::test]
    async fn revoking_sessions_pages_through_then_deletes_each_and_counts() {
        let caller = Recorded::answering(|request| {
            if request.method == Method::GET {
                let first = request.query.contains(&("page", "1".to_string()));
                Ok(if first {
                    json!({ "data": [{ "id": "s1" }, { "id": "s2" }], "metadata": { "next_page": 2 } })
                } else {
                    json!({ "data": [{ "id": "s3" }], "metadata": { "next_page": null } })
                })
            } else {
                Ok(Value::Null)
            }
        });

        let result = run(&caller, "acme", &on("revoke_sessions")).await.unwrap();

        assert_eq!(
            result,
            IamResult::SessionsRevoked(SessionsRevoked {
                id: ID.to_string(),
                revoked: 3
            })
        );
        let calls = caller.calls();
        assert_eq!(calls.len(), 5);
        assert_eq!(calls[0].2[1], ("page", "1".to_string()));
        assert_eq!(calls[1].2[1], ("page", "2".to_string()));
        for (call, session) in calls[2..].iter().zip(["s1", "s2", "s3"]) {
            assert_eq!(call.0, Method::DELETE);
            assert_eq!(
                call.1,
                format!("/realms/acme/users/{ID}/sessions/{session}")
            );
        }
    }

    #[tokio::test]
    async fn session_paging_is_bounded_even_when_ferriskey_never_stops() {
        let caller = Recorded::answering(|request| {
            let page: u32 = request
                .query
                .iter()
                .find(|(key, _)| *key == "page")
                .and_then(|(_, value)| value.parse().ok())
                .unwrap();
            Ok(json!({ "data": [], "metadata": { "next_page": page + 1 } }))
        });

        let result = run(&caller, "acme", &on("revoke_sessions")).await.unwrap();

        assert_eq!(caller.calls().len(), SESSION_PAGES as usize);
        assert_eq!(
            result,
            IamResult::SessionsRevoked(SessionsRevoked {
                id: ID.to_string(),
                revoked: 0
            })
        );
    }

    #[tokio::test]
    async fn a_missing_user_is_a_refusal_and_a_down_ferriskey_a_retry() {
        let missing = Recorded::answering(|_| Err(not_found()));
        let down =
            Recorded::answering(|_| Err(ApiFailure::Retry("FerrisKey is unreachable".to_string())));

        for kind in [
            "get",
            "set_enabled",
            "reset_password",
            "unlock",
            "revoke_sessions",
            "delete",
        ] {
            let body = json!({ "type": format!("users.{kind}"), "id": ID, "enabled": true });
            assert_eq!(
                run(&missing, "acme", &operation(body.clone()))
                    .await
                    .unwrap_err(),
                IamError::rejected("the realm or the user was not found"),
                "{kind}"
            );
            assert!(
                run(&down, "acme", &operation(body))
                    .await
                    .unwrap_err()
                    .is_retry()
            );
        }
    }

    #[tokio::test]
    async fn an_application_operation_is_not_handled_here() {
        let caller = Recorded::answering(|_| Ok(json!({})));

        assert!(
            run(&caller, "acme", &IamOperation::AdminAccessIssue)
                .await
                .is_err()
        );
        assert!(caller.calls().is_empty());
    }
}
