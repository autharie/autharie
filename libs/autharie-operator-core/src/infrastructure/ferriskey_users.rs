use reqwest::Method;
use serde_json::{Value, json};

use crate::domain::agents::AgentsError;
use crate::domain::iam::result::{
    IamResult, UserCreated, UserDetail, UserEnabled, UserPasswordReset, UserRef, UserSession,
    UserSessionsRevoked,
};
use crate::domain::iam::{IamError, MAX_PAGE_SIZE, NewUser, UserId};

use super::ferriskey_admin_user::temporary_password;
use super::ferriskey_agents::{Caller, segment, text};
use super::ferriskey_clients::next_page;
use super::ferriskey_iam::{owned, user_of};
use super::ferriskey_webhooks::{ApiFailure, ApiRequest};

const MAX_SESSION_PAGES: usize = 4;

fn not_found() -> IamError {
    IamError::rejected("the user was not found")
}

fn duplicate() -> IamError {
    IamError::rejected("a user with this email or username already exists")
}

fn malformed() -> IamError {
    IamError::rejected("FerrisKey answered a user in a shape the operator does not know")
}

fn invalid_name(error: AgentsError) -> IamError {
    match error {
        AgentsError::Retry { message } => IamError::Retry { message },
        AgentsError::Rejected { message } => IamError::Rejected { message },
        AgentsError::NotFound => not_found(),
    }
}

fn failed(failure: ApiFailure) -> IamError {
    match failure {
        ApiFailure::Unauthorized => IamError::Retry {
            message: "FerrisKey refused the admin token".to_string(),
        },
        ApiFailure::Retry(message) => IamError::Retry { message },
        ApiFailure::Rejected { status: 404, .. } => not_found(),
        ApiFailure::Rejected { message, .. } => IamError::Rejected { message },
    }
}

async fn send<C: Caller>(caller: &C, request: ApiRequest) -> Result<Value, IamError> {
    caller.call(&request).await.map_err(failed)
}

fn user_path(realm: &str, id: UserId) -> Result<String, IamError> {
    Ok(format!(
        "/realms/{}/users/{}",
        segment(realm).map_err(invalid_name)?,
        id.get().hyphenated()
    ))
}

pub fn get_request(realm: &str, id: UserId) -> Result<ApiRequest, IamError> {
    Ok(ApiRequest::new(Method::GET, user_path(realm, id)?))
}

pub fn sessions_request(realm: &str, id: UserId, page: u32) -> Result<ApiRequest, IamError> {
    let request = ApiRequest::new(Method::GET, format!("{}/sessions", user_path(realm, id)?))
        .query("limit", MAX_PAGE_SIZE);

    Ok(if page > 1 {
        request.query("page", page)
    } else {
        request
    })
}

pub fn create_request(realm: &str, user: &NewUser) -> Result<ApiRequest, IamError> {
    let mut body = json!({
        "username": user.username.as_ref().map_or(user.email.as_str(), |name| name.as_str()),
        "email": user.email.as_str(),
        "email_verified": false,
    });
    if let Some(name) = &user.firstname {
        body["firstname"] = json!(name.as_str());
    }
    if let Some(name) = &user.lastname {
        body["lastname"] = json!(name.as_str());
    }

    Ok(ApiRequest::new(
        Method::POST,
        format!("/realms/{}/users", segment(realm).map_err(invalid_name)?),
    )
    .body(body))
}

pub fn set_enabled_request(realm: &str, id: UserId, enabled: bool) -> Result<ApiRequest, IamError> {
    Ok(ApiRequest::new(Method::PUT, user_path(realm, id)?).body(json!({ "enabled": enabled })))
}

pub fn reset_password_request(
    realm: &str,
    id: UserId,
    password: &str,
) -> Result<ApiRequest, IamError> {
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

pub fn unlock_request(realm: &str, id: UserId) -> Result<ApiRequest, IamError> {
    Ok(ApiRequest::new(
        Method::POST,
        format!("{}/unlock", user_path(realm, id)?),
    ))
}

pub fn delete_session_request(
    realm: &str,
    id: UserId,
    session: &str,
) -> Result<ApiRequest, IamError> {
    Ok(ApiRequest::new(
        Method::DELETE,
        format!(
            "{}/sessions/{}",
            user_path(realm, id)?,
            segment(session).map_err(|_| malformed())?
        ),
    ))
}

pub fn delete_request(realm: &str, id: UserId) -> Result<ApiRequest, IamError> {
    Ok(ApiRequest::new(Method::DELETE, user_path(realm, id)?))
}

fn session_of(value: &Value) -> Option<UserSession> {
    Some(UserSession {
        id: text(value, "id")?.to_string(),
        ip_address: owned(value, "ip_address"),
        user_agent: owned(value, "user_agent"),
        created_at: owned(value, "created_at"),
        last_seen_at: owned(value, "last_seen_at"),
    })
}

fn sessions_of(body: &Value) -> Result<Vec<UserSession>, IamError> {
    body["data"]
        .as_array()
        .or_else(|| body.as_array())
        .ok_or_else(malformed)?
        .iter()
        .map(|item| session_of(item).ok_or_else(malformed))
        .collect()
}

fn required_actions(user: &Value) -> Vec<String> {
    user["required_actions"]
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

fn created_id(body: &Value) -> Result<String, IamError> {
    text(body, "id")
        .or_else(|| text(&body["data"], "id"))
        .map(ToOwned::to_owned)
        .ok_or_else(malformed)
}

pub(super) async fn get<C: Caller>(
    caller: &C,
    realm: &str,
    id: UserId,
) -> Result<IamResult, IamError> {
    let body = send(caller, get_request(realm, id)?).await?;
    let user = if body["data"].is_object() {
        &body["data"]
    } else {
        &body
    };
    let summary = user_of(user).ok_or_else(malformed)?;
    let sessions = sessions_of(&send(caller, sessions_request(realm, id, 1)?).await?)?;

    Ok(IamResult::UserDetail(Box::new(UserDetail {
        summary,
        required_actions: required_actions(user),
        sessions,
    })))
}

pub(super) async fn create<C: Caller>(
    caller: &C,
    realm: &str,
    user: &NewUser,
) -> Result<IamResult, IamError> {
    let created =
        caller
            .call(&create_request(realm, user)?)
            .await
            .map_err(|failure| match failure {
                ApiFailure::Rejected { status: 409, .. } => duplicate(),
                other => failed(other),
            })?;
    let id = created_id(&created)?;
    let uuid = uuid::Uuid::parse_str(&id).map_err(|_| malformed())?;
    let password = temporary_password();

    let set = match reset_password_request(realm, UserId::from(uuid), &password) {
        Ok(request) => send(caller, request).await,
        Err(error) => Err(error),
    };
    if set.is_err() {
        return Err(IamError::rejected(
            "the user was created but its temporary password could not be set: use reset password on the new user",
        ));
    }

    Ok(IamResult::UserCreated(UserCreated {
        id,
        username: user
            .username
            .as_ref()
            .map_or(user.email.as_str(), |name| name.as_str())
            .to_string(),
        temporary_password: password,
    }))
}

pub(super) async fn set_enabled<C: Caller>(
    caller: &C,
    realm: &str,
    id: UserId,
    enabled: bool,
) -> Result<IamResult, IamError> {
    send(caller, set_enabled_request(realm, id, enabled)?).await?;

    Ok(IamResult::UserEnabled(UserEnabled {
        id: id.get().hyphenated().to_string(),
        enabled,
    }))
}

pub(super) async fn reset_password<C: Caller>(
    caller: &C,
    realm: &str,
    id: UserId,
) -> Result<IamResult, IamError> {
    let password = temporary_password();
    send(caller, reset_password_request(realm, id, &password)?).await?;

    Ok(IamResult::UserPasswordReset(UserPasswordReset {
        id: id.get().hyphenated().to_string(),
        temporary_password: password,
    }))
}

pub(super) async fn unlock<C: Caller>(
    caller: &C,
    realm: &str,
    id: UserId,
) -> Result<IamResult, IamError> {
    send(caller, unlock_request(realm, id)?).await?;

    Ok(IamResult::UserUnlocked(UserRef {
        id: id.get().hyphenated().to_string(),
    }))
}

pub(super) async fn revoke_sessions<C: Caller>(
    caller: &C,
    realm: &str,
    id: UserId,
) -> Result<IamResult, IamError> {
    let mut sessions = Vec::new();
    let mut page = 1;

    for _ in 0..MAX_SESSION_PAGES {
        let body = send(caller, sessions_request(realm, id, page)?).await?;
        sessions.extend(sessions_of(&body)?);
        match next_page(&body) {
            Some(next) if next > page => page = next,
            _ => break,
        }
    }

    let mut revoked = 0u32;
    for session in &sessions {
        send(caller, delete_session_request(realm, id, &session.id)?).await?;
        revoked += 1;
    }

    Ok(IamResult::UserSessionsRevoked(UserSessionsRevoked {
        id: id.get().hyphenated().to_string(),
        revoked,
    }))
}

pub(super) async fn delete<C: Caller>(
    caller: &C,
    realm: &str,
    id: UserId,
) -> Result<IamResult, IamError> {
    send(caller, delete_request(realm, id)?).await?;

    Ok(IamResult::UserDeleted(UserRef {
        id: id.get().hyphenated().to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::domain::iam::IamOperation;
    use crate::infrastructure::test_support::serve;

    const USER: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a33";

    type Script = Box<dyn Fn(&ApiRequest) -> Result<Value, ApiFailure> + Send + Sync>;

    struct Fake {
        log: Mutex<Vec<ApiRequest>>,
        script: Script,
    }

    impl Fake {
        fn answering(
            script: impl Fn(&ApiRequest) -> Result<Value, ApiFailure> + Send + Sync + 'static,
        ) -> Self {
            Self {
                log: Mutex::new(Vec::new()),
                script: Box::new(script),
            }
        }

        fn calls(&self) -> Vec<ApiRequest> {
            self.log.lock().expect("not poisoned").clone()
        }

        fn steps(&self) -> Vec<String> {
            self.calls()
                .iter()
                .map(|call| format!("{} {}", call.method, call.path))
                .collect()
        }
    }

    impl Caller for Fake {
        async fn call(&self, request: &ApiRequest) -> Result<Value, ApiFailure> {
            self.log.lock().expect("not poisoned").push(request.clone());
            (self.script)(request)
        }
    }

    fn id() -> UserId {
        let IamOperation::UsersGet { id } = IamOperation::try_from(
            json!({ "type": "users.get", "id": USER })
                .to_string()
                .as_str(),
        )
        .unwrap() else {
            panic!("a get");
        };
        id
    }

    fn new_user(extra: Value) -> NewUser {
        let mut raw = json!({ "type": "users.create", "email": "ann@acme.test" });
        for (key, value) in extra.as_object().unwrap() {
            raw[key] = value.clone();
        }
        let IamOperation::UsersCreate { user } =
            IamOperation::try_from(raw.to_string().as_str()).unwrap()
        else {
            panic!("a create");
        };
        user
    }

    fn failure(status: u16) -> ApiFailure {
        ApiFailure::Rejected {
            status,
            message: format!("FerrisKey answered {status}"),
        }
    }

    fn user_json() -> Value {
        json!({
            "id": USER,
            "username": "ann",
            "email": "ann@acme.test",
            "firstname": "Ann",
            "lastname": null,
            "enabled": true,
            "email_verified": false,
            "created_at": "2026-10-23T10:00:00Z",
            "required_actions": ["UPDATE_PASSWORD"]
        })
    }

    fn session(n: u32) -> Value {
        json!({ "id": format!("s{n}"), "ip_address": "1.2.3.4", "created_at": "t" })
    }

    #[test]
    fn spec_iam_6_requests_have_the_documented_method_path_query_and_body() {
        let get = get_request("acme", id()).unwrap();
        assert_eq!(
            (get.method, get.path.as_str()),
            (Method::GET, format!("/realms/acme/users/{USER}").as_str())
        );
        assert!(get.query.is_empty() && get.body.is_none());

        let sessions = sessions_request("acme", id(), 1).unwrap();
        assert_eq!(sessions.path, format!("/realms/acme/users/{USER}/sessions"));
        assert_eq!(sessions.query, vec![("limit", "50".to_string())]);
        let second = sessions_request("acme", id(), 2).unwrap();
        assert_eq!(
            second.query,
            vec![("limit", "50".to_string()), ("page", "2".to_string())]
        );

        let create = create_request("acme", &new_user(json!({}))).unwrap();
        assert_eq!(
            (create.method, create.path.as_str()),
            (Method::POST, "/realms/acme/users")
        );
        assert_eq!(
            create.body,
            Some(
                json!({ "username": "ann@acme.test", "email": "ann@acme.test", "email_verified": false })
            )
        );
        let named = create_request(
            "acme",
            &new_user(json!({ "username": "ann", "firstname": "Ann", "lastname": "Lee" })),
        )
        .unwrap();
        assert_eq!(
            named.body,
            Some(json!({
                "username": "ann", "email": "ann@acme.test", "email_verified": false,
                "firstname": "Ann", "lastname": "Lee"
            }))
        );

        let enabled = set_enabled_request("acme", id(), false).unwrap();
        assert_eq!(
            (enabled.method, enabled.body),
            (Method::PUT, Some(json!({ "enabled": false })))
        );
        assert_eq!(enabled.path, format!("/realms/acme/users/{USER}"));

        let reset = reset_password_request("acme", id(), "pw").unwrap();
        assert_eq!(reset.method, Method::PUT);
        assert_eq!(
            reset.path,
            format!("/realms/acme/users/{USER}/reset-password")
        );
        assert_eq!(
            reset.body,
            Some(json!({ "value": "pw", "temporary": true, "credential_type": "password" }))
        );

        let unlock = unlock_request("acme", id()).unwrap();
        assert_eq!(
            (unlock.method, unlock.path),
            (Method::POST, format!("/realms/acme/users/{USER}/unlock"))
        );

        let session = delete_session_request("acme", id(), "s1").unwrap();
        assert_eq!(
            (session.method, session.path),
            (
                Method::DELETE,
                format!("/realms/acme/users/{USER}/sessions/s1")
            )
        );

        let delete = delete_request("acme", id()).unwrap();
        assert_eq!(
            (delete.method, delete.path),
            (Method::DELETE, format!("/realms/acme/users/{USER}"))
        );
    }

    #[test]
    fn a_realm_or_session_that_could_change_the_path_never_reaches_it() {
        for realm in ["", "..", "a/b", "a?b"] {
            assert!(get_request(realm, id()).is_err());
            assert!(create_request(realm, &new_user(json!({}))).is_err());
        }
        assert!(delete_session_request("acme", id(), "../x").is_err());
    }

    #[tokio::test]
    async fn a_user_is_read_with_its_required_actions_and_sessions() {
        let fake = Fake::answering(|request| {
            Ok(if request.path.ends_with("/sessions") {
                json!({ "data": [session(1)], "metadata": {} })
            } else {
                json!({ "data": user_json() })
            })
        });

        let IamResult::UserDetail(detail) = get(&fake, "acme", id()).await.unwrap() else {
            panic!("a detail");
        };

        assert_eq!(detail.summary.lastname, "");
        assert_eq!(detail.required_actions, ["UPDATE_PASSWORD"]);
        assert_eq!(detail.sessions[0].id, "s1");
        assert_eq!(detail.sessions[0].user_agent, "");
        assert_eq!(
            fake.steps(),
            [
                format!("GET /realms/acme/users/{USER}"),
                format!("GET /realms/acme/users/{USER}/sessions")
            ]
        );
    }

    #[tokio::test]
    async fn spec_iam_8_an_unreadable_answer_is_refused_never_partially_returned() {
        let bad_user = Fake::answering(|_| Ok(json!({ "data": { "username": "ann" } })));
        let bad_sessions = Fake::answering(|request| {
            Ok(if request.path.ends_with("/sessions") {
                json!({ "data": [session(1), { "ip_address": "x" }] })
            } else {
                user_json()
            })
        });
        let no_sessions = Fake::answering(|request| {
            Ok(if request.path.ends_with("/sessions") {
                json!({ "unexpected": true })
            } else {
                user_json()
            })
        });
        let no_id = Fake::answering(|_| Ok(json!({})));
        let bad_id = Fake::answering(|_| Ok(json!({ "id": "../x" })));

        for fake in [&bad_user, &bad_sessions, &no_sessions] {
            assert!(matches!(
                get(fake, "acme", id()).await,
                Err(IamError::Rejected { .. })
            ));
        }
        for fake in [&no_id, &bad_id] {
            let error = create(fake, "acme", &new_user(json!({})))
                .await
                .unwrap_err();
            assert!(matches!(error, IamError::Rejected { .. }));
            assert_eq!(fake.calls().len(), 1);
        }
        let revoke = Fake::answering(|_| Ok(json!({ "data": "nope" })));
        assert!(revoke_sessions(&revoke, "acme", id()).await.is_err());
        assert_eq!(revoke.calls().len(), 1);
    }

    #[tokio::test]
    async fn a_missing_user_is_rejected_on_every_operation_and_a_down_ferriskey_is_retried() {
        let missing = Fake::answering(|_| Err(failure(404)));
        let down = Fake::answering(|_| Err(ApiFailure::Retry("down".to_string())));
        let unauthorized = Fake::answering(|_| Err(ApiFailure::Unauthorized));

        let results = [
            get(&missing, "acme", id()).await,
            set_enabled(&missing, "acme", id(), true).await,
            reset_password(&missing, "acme", id()).await,
            unlock(&missing, "acme", id()).await,
            revoke_sessions(&missing, "acme", id()).await,
            delete(&missing, "acme", id()).await,
        ];
        for result in results {
            assert_eq!(
                result.unwrap_err(),
                IamError::rejected("the user was not found")
            );
        }
        assert!(delete(&down, "acme", id()).await.unwrap_err().is_retry());
        assert!(
            get(&unauthorized, "acme", id())
                .await
                .unwrap_err()
                .is_retry()
        );
        assert!(
            create(&down, "acme", &new_user(json!({})))
                .await
                .unwrap_err()
                .is_retry()
        );
    }

    #[tokio::test]
    async fn a_duplicate_on_create_is_rejected_and_other_failures_keep_their_class() {
        let conflict = Fake::answering(|_| Err(failure(409)));
        let invalid = Fake::answering(|_| Err(failure(400)));

        assert_eq!(
            create(&conflict, "acme", &new_user(json!({})))
                .await
                .unwrap_err(),
            IamError::rejected("a user with this email or username already exists")
        );
        assert_eq!(
            create(&invalid, "acme", &new_user(json!({})))
                .await
                .unwrap_err(),
            IamError::rejected("FerrisKey answered 400")
        );
    }

    #[tokio::test]
    async fn spec_iam_7_a_created_user_gets_a_24_character_temporary_password_sealed_once() {
        let fake = Fake::answering(|request| {
            Ok(if request.method == Method::POST {
                json!({ "data": { "id": USER } })
            } else {
                Value::Null
            })
        });

        let result = create(&fake, "acme", &new_user(json!({}))).await.unwrap();

        let IamResult::UserCreated(created) = &result else {
            panic!("created");
        };
        assert_eq!(created.id, USER);
        assert_eq!(created.username, "ann@acme.test");
        let password = &created.temporary_password;
        assert_eq!(password.chars().count(), 24);
        assert!(password.chars().any(|c| c.is_ascii_uppercase()));
        assert!(password.chars().any(|c| c.is_ascii_lowercase()));
        assert!(password.chars().any(|c| c.is_ascii_digit()));
        assert!(password.chars().any(|c| !c.is_ascii_alphanumeric()));
        assert_eq!(
            fake.steps(),
            [
                "POST /realms/acme/users".to_string(),
                format!("PUT /realms/acme/users/{USER}/reset-password")
            ]
        );
        assert_eq!(
            fake.calls()[1].body.as_ref().unwrap()["value"],
            json!(password)
        );
        assert_eq!(
            fake.calls()[1].body.as_ref().unwrap()["temporary"],
            json!(true)
        );
        assert!(!format!("{result:?}").contains(password.as_str()));
    }

    #[tokio::test]
    async fn spec_iam_7_a_reset_seals_a_fresh_password_that_is_in_no_debug() {
        let fake = Fake::answering(|_| Ok(Value::Null));

        let first = reset_password(&fake, "acme", id()).await.unwrap();
        let second = reset_password(&fake, "acme", id()).await.unwrap();

        let (IamResult::UserPasswordReset(a), IamResult::UserPasswordReset(b)) = (&first, &second)
        else {
            panic!("resets");
        };
        assert_eq!(a.id, USER);
        assert_eq!(a.temporary_password.chars().count(), 24);
        assert_ne!(a.temporary_password, b.temporary_password);
        let shown = format!("{first:?} {fake_calls:?}", fake_calls = fake.calls().len());
        assert!(!shown.contains(&a.temporary_password));
    }

    #[tokio::test]
    async fn a_password_that_fails_to_set_after_the_creation_is_never_a_half_success() {
        for failing in [
            ApiFailure::Retry("down".to_string()),
            failure(500),
            failure(404),
        ] {
            let fake = Fake::answering(move |request| {
                if request.method == Method::POST {
                    Ok(json!({ "id": USER }))
                } else {
                    Err(failing.clone())
                }
            });

            let error = create(&fake, "acme", &new_user(json!({})))
                .await
                .unwrap_err();

            let IamError::Rejected { message } = error else {
                panic!("rejected, not retried");
            };
            assert!(message.contains("reset password"), "{message}");
            assert!(!message.contains(USER));
            assert_eq!(fake.calls().len(), 2);
        }
    }

    #[tokio::test]
    async fn the_simple_writes_report_the_user_and_the_new_state() {
        let fake = Fake::answering(|_| Ok(Value::Null));

        assert_eq!(
            set_enabled(&fake, "acme", id(), false).await.unwrap(),
            IamResult::UserEnabled(UserEnabled {
                id: USER.to_string(),
                enabled: false
            })
        );
        assert_eq!(
            unlock(&fake, "acme", id()).await.unwrap(),
            IamResult::UserUnlocked(UserRef {
                id: USER.to_string()
            })
        );
        assert_eq!(
            delete(&fake, "acme", id()).await.unwrap(),
            IamResult::UserDeleted(UserRef {
                id: USER.to_string()
            })
        );
    }

    #[tokio::test]
    async fn spec_iam_9_revoking_sessions_stops_after_four_pages_and_counts() {
        let fake = Fake::answering(|request| {
            if request.method == Method::GET {
                let page: u32 = request
                    .query
                    .iter()
                    .find(|(key, _)| *key == "page")
                    .map_or(1, |(_, value)| value.parse().unwrap());
                Ok(json!({
                    "data": [session(page * 10), session(page * 10 + 1)],
                    "metadata": { "next_page": page + 1 }
                }))
            } else {
                Ok(Value::Null)
            }
        });

        let IamResult::UserSessionsRevoked(done) =
            revoke_sessions(&fake, "acme", id()).await.unwrap()
        else {
            panic!("revoked");
        };

        assert_eq!(done.revoked, 8);
        let gets = fake
            .calls()
            .iter()
            .filter(|c| c.method == Method::GET)
            .count();
        let deletes = fake
            .calls()
            .iter()
            .filter(|c| c.method == Method::DELETE)
            .count();
        assert_eq!((gets, deletes), (4, 8));
        assert!(
            fake.steps()
                .contains(&format!("DELETE /realms/acme/users/{USER}/sessions/s41"))
        );
    }

    #[tokio::test]
    async fn revoking_with_no_session_lists_once_and_reports_zero() {
        let fake =
            Fake::answering(|_| Ok(json!({ "data": [], "metadata": { "next_page": null } })));

        let IamResult::UserSessionsRevoked(done) =
            revoke_sessions(&fake, "acme", id()).await.unwrap()
        else {
            panic!("revoked");
        };

        assert_eq!(done.revoked, 0);
        assert_eq!(fake.calls().len(), 1);
    }

    #[tokio::test]
    async fn a_no_content_answer_is_accepted_on_the_wire() {
        let (url, server) = serve(vec![(204, ""), (204, "")]);
        let api = super::super::ferriskey_webhooks::FerriskeyWebhookApi::new();

        for request in [
            unlock_request("acme", id()).unwrap(),
            delete_request("acme", id()).unwrap(),
        ] {
            assert_eq!(api.execute(&url, "t", &request).await, Ok(Value::Null));
        }

        let seen = server.join().unwrap();
        assert!(
            seen[0]
                .head
                .starts_with(&format!("POST /realms/acme/users/{USER}/unlock"))
        );
        assert!(
            seen[1]
                .head
                .starts_with(&format!("DELETE /realms/acme/users/{USER} "))
        );
    }
}
