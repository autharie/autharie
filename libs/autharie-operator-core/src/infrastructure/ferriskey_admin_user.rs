use rand::Rng;
use rand::rngs::OsRng;
use reqwest::Method;
use serde_json::{Value, json};

use crate::domain::agents::AgentsError;
use crate::domain::iam::result::AdminUser;

use super::ferriskey_admin_access::{ADMIN_REALM, ADMIN_ROLE, assign_role_request, ensure_role};
use super::ferriskey_agents::{Caller, client_path, id_of, items, malformed, segment, send, text};
use super::ferriskey_webhooks::{ApiRequest, PAGE_LIMIT};

/// FerrisKey lists a user's realms from the roles held on the client `<realm>-realm`
/// that lives in `master`, and ignores a role that belongs to no client. `autharie-admin`
/// is such a role, so on its own it leaves `master` out of the realm switcher: the
/// admin also holds one on the client of `master` itself.
const MASTER_REALM_CLIENT: &str = "master-realm";
const MASTER_REALM_ROLE: &str = "autharie-master-realm-admin";
const MASTER_REALM_PERMISSIONS: [&str; 1] = ["manage_realm"];

const PASSWORD_LENGTH: usize = 24;
/// Specials FerrisKey's password policy counts, without quotes, backslashes or
/// spaces that make a password awkward to copy from a dialog.
const PASSWORD_SPECIALS: &[u8] = b"!@#%^*-_=+.?";
const PASSWORD_ALPHABET: &[u8] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!@#%^*-_=+.?";

fn find_user_request(realm: &str, email: &str) -> Result<ApiRequest, AgentsError> {
    Ok(
        ApiRequest::new(Method::GET, format!("/realms/{}/users", segment(realm)?))
            .query("username", email)
            .query("limit", PAGE_LIMIT),
    )
}

fn create_user_request(realm: &str, email: &str) -> Result<ApiRequest, AgentsError> {
    Ok(
        ApiRequest::new(Method::POST, format!("/realms/{}/users", segment(realm)?)).body(json!({
            "username": email,
            "email": email,
            "email_verified": true,
        })),
    )
}

fn find_realm_client_request(realm: &str) -> Result<ApiRequest, AgentsError> {
    Ok(
        ApiRequest::new(Method::GET, format!("/realms/{}/clients", segment(realm)?))
            .query("client_id_exact", MASTER_REALM_CLIENT)
            .query("limit", 10),
    )
}

fn client_roles_path(realm: &str, client: &str) -> Result<String, AgentsError> {
    Ok(format!("{}/roles", client_path(realm, client)?))
}

fn create_client_role_request(realm: &str, client: &str) -> Result<ApiRequest, AgentsError> {
    Ok(
        ApiRequest::new(Method::POST, client_roles_path(realm, client)?).body(json!({
            "name": MASTER_REALM_ROLE,
            "description": "Lets the admin Autharie issued see master in the realm switcher",
            "permissions": MASTER_REALM_PERMISSIONS,
        })),
    )
}

fn user_path(realm: &str, user: &str) -> Result<String, AgentsError> {
    Ok(format!(
        "/realms/{}/users/{}",
        segment(realm)?,
        segment(user)?
    ))
}

fn roles_of_request(realm: &str, user: &str) -> Result<ApiRequest, AgentsError> {
    Ok(ApiRequest::new(
        Method::GET,
        format!("{}/roles", user_path(realm, user)?),
    ))
}

fn reset_password_request(
    realm: &str,
    user: &str,
    password: &str,
) -> Result<ApiRequest, AgentsError> {
    Ok(ApiRequest::new(
        Method::PUT,
        format!("{}/reset-password", user_path(realm, user)?),
    )
    .body(json!({
        "value": password,
        "temporary": true,
        "credential_type": "password",
    })))
}

fn meets_policy(password: &str) -> bool {
    password.chars().any(|c| c.is_ascii_uppercase())
        && password.chars().any(|c| c.is_ascii_lowercase())
        && password.chars().any(|c| c.is_ascii_digit())
        && password.bytes().any(|c| PASSWORD_SPECIALS.contains(&c))
}

pub(super) fn temporary_password() -> String {
    loop {
        let password: String = (0..PASSWORD_LENGTH)
            .map(|_| char::from(PASSWORD_ALPHABET[OsRng.gen_range(0..PASSWORD_ALPHABET.len())]))
            .collect();
        if meets_policy(&password) {
            return password;
        }
    }
}

fn same_email(user: &Value, email: &str) -> bool {
    let matches = |key| text(user, key).is_some_and(|found| found.eq_ignore_ascii_case(email));

    matches("username") || matches("email")
}

async fn ensure_user<C: Caller>(
    caller: &C,
    realm: &str,
    email: &str,
) -> Result<String, AgentsError> {
    let body = send(caller, find_user_request(realm, email)?).await?;

    match items(&body)
        .into_iter()
        .find(|user| same_email(user, email))
    {
        Some(user) => id_of(user, "a user"),
        None => id_of(
            &send(caller, create_user_request(realm, email)?).await?,
            "a user",
        ),
    }
}

/// The role on the client of `master`, which FerrisKey reads to list a user's realms.
async fn ensure_realm_client_role<C: Caller>(
    caller: &C,
    realm: &str,
) -> Result<String, AgentsError> {
    let clients = send(caller, find_realm_client_request(realm)?).await?;
    let client = items(&clients)
        .into_iter()
        .find(|client| text(client, "client_id") == Some(MASTER_REALM_CLIENT))
        .ok_or_else(|| malformed("a realm without its 'master-realm' client"))
        .and_then(|client| id_of(client, "a client"))?;

    let roles = send(
        caller,
        ApiRequest::new(Method::GET, client_roles_path(realm, &client)?),
    )
    .await?;

    match items(&roles)
        .into_iter()
        .find(|role| text(role, "name") == Some(MASTER_REALM_ROLE))
    {
        Some(role) => id_of(role, "a role"),
        None => id_of(
            &send(caller, create_client_role_request(realm, &client)?).await?,
            "a role",
        ),
    }
}

async fn ensure_assigned<C: Caller>(
    caller: &C,
    realm: &str,
    user: &str,
    role: &str,
    name: &str,
) -> Result<(), AgentsError> {
    let body = send(caller, roles_of_request(realm, user)?).await?;
    let held = items(&body)
        .into_iter()
        .any(|held| text(held, "id") == Some(role) || text(held, "name") == Some(name));

    if held {
        return Ok(());
    }

    send(caller, assign_role_request(realm, user, role)?)
        .await
        .map(|_| ())
}

pub(super) async fn issue<C: Caller>(
    caller: &C,
    realm: &str,
    email: &str,
) -> Result<AdminUser, AgentsError> {
    if realm != ADMIN_REALM {
        return Err(AgentsError::Rejected {
            message: format!("an admin user is issued in the realm '{ADMIN_REALM}' only"),
        });
    }

    let role = ensure_role(caller, realm).await?;
    let realm_role = ensure_realm_client_role(caller, realm).await?;
    let user = ensure_user(caller, realm, email).await?;
    ensure_assigned(caller, realm, &user, &role, ADMIN_ROLE).await?;
    ensure_assigned(caller, realm, &user, &realm_role, MASTER_REALM_ROLE).await?;
    let password = temporary_password();
    send(caller, reset_password_request(realm, &user, &password)?).await?;

    Ok(AdminUser {
        username: email.to_string(),
        password,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::super::ferriskey_webhooks::ApiFailure;
    use super::*;

    const EMAIL: &str = "alice@acme.test";
    const ROLE: &str = "00000000-0000-4000-8000-0000000000b1";
    const REALM_ROLE: &str = "00000000-0000-4000-8000-0000000000b2";
    const REALM_CLIENT: &str = "00000000-0000-4000-8000-0000000000d1";
    const USER: &str = "00000000-0000-4000-8000-0000000000c1";

    type Logged = (Method, String, Option<Value>);

    struct World {
        log: Mutex<Vec<Logged>>,
        existing_user: Option<Value>,
        held_roles: Value,
        realm_client: bool,
        realm_role: bool,
        fail_on: Option<(Method, &'static str)>,
    }

    impl World {
        fn new() -> Self {
            Self {
                log: Mutex::new(Vec::new()),
                existing_user: None,
                held_roles: json!([]),
                realm_client: true,
                realm_role: false,
                fail_on: None,
            }
        }

        fn calls(&self) -> Vec<(String, String)> {
            self.log
                .lock()
                .expect("not poisoned")
                .iter()
                .map(|(method, path, _)| (method.to_string(), path.clone()))
                .collect()
        }

        fn body_of(&self, method: Method, path: &str) -> Option<Value> {
            self.log
                .lock()
                .expect("not poisoned")
                .iter()
                .find(|(m, p, _)| *m == method && p == path)
                .and_then(|(_, _, body)| body.clone())
        }
    }

    impl Caller for World {
        async fn call(&self, request: &ApiRequest) -> Result<Value, ApiFailure> {
            self.log.lock().expect("not poisoned").push((
                request.method.clone(),
                request.path.clone(),
                request.body.clone(),
            ));
            if let Some((method, suffix)) = &self.fail_on
                && request.method == *method
                && request.path.ends_with(suffix)
            {
                return Err(ApiFailure::Retry("FerrisKey is unreachable".to_string()));
            }
            let roles_path = format!("/realms/master/users/{USER}/roles");
            let client_roles = format!("/realms/master/clients/{REALM_CLIENT}/roles");
            Ok(match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/realms/master/roles") => {
                    json!({ "data": [{ "id": ROLE, "name": "autharie-admin" }] })
                }
                ("GET", "/realms/master/users") => match &self.existing_user {
                    Some(user) => json!({ "data": [
                        { "id": "other", "username": "alice@acme.test.evil" },
                        user
                    ] }),
                    None => json!({ "data": [] }),
                },
                ("GET", "/realms/master/clients") if self.realm_client => {
                    json!({ "data": [{ "id": REALM_CLIENT, "client_id": "master-realm" }] })
                }
                ("GET", "/realms/master/clients") => json!({ "data": [] }),
                ("GET", path) if path == client_roles && self.realm_role => {
                    json!({ "data": [{ "id": REALM_ROLE, "name": "autharie-master-realm-admin" }] })
                }
                ("GET", path) if path == client_roles => json!({ "data": [] }),
                ("POST", path) if path == client_roles => json!({ "data": { "id": REALM_ROLE } }),
                ("POST", "/realms/master/users") => json!({ "data": { "id": USER } }),
                ("GET", path) if path == roles_path => json!({ "data": self.held_roles }),
                _ => json!({}),
            })
        }
    }

    fn step(method: &str, path: &str) -> (String, String) {
        (method.to_string(), path.to_string())
    }

    #[tokio::test]
    async fn a_first_issue_creates_the_user_assigns_the_role_and_sets_a_temporary_password() {
        let world = World::new();

        let issued = issue(&world, "master", EMAIL).await.expect("issued");

        assert_eq!(issued.username, EMAIL);
        assert_eq!(
            world.calls(),
            vec![
                step("GET", "/realms/master/roles"),
                step("GET", "/realms/master/clients"),
                step(
                    "GET",
                    &format!("/realms/master/clients/{REALM_CLIENT}/roles")
                ),
                step(
                    "POST",
                    &format!("/realms/master/clients/{REALM_CLIENT}/roles")
                ),
                step("GET", "/realms/master/users"),
                step("POST", "/realms/master/users"),
                step("GET", &format!("/realms/master/users/{USER}/roles")),
                step("POST", &format!("/realms/master/users/{USER}/roles/{ROLE}")),
                step("GET", &format!("/realms/master/users/{USER}/roles")),
                step(
                    "POST",
                    &format!("/realms/master/users/{USER}/roles/{REALM_ROLE}")
                ),
                step(
                    "PUT",
                    &format!("/realms/master/users/{USER}/reset-password")
                ),
            ]
        );
        let created = world
            .body_of(Method::POST, "/realms/master/users")
            .expect("a body");
        assert_eq!(
            created,
            json!({ "username": EMAIL, "email": EMAIL, "email_verified": true })
        );
    }

    #[tokio::test]
    async fn the_password_set_is_the_one_handed_out_and_must_be_changed() {
        let world = World::new();

        let issued = issue(&world, "master", EMAIL).await.expect("issued");

        let body = world
            .body_of(
                Method::PUT,
                &format!("/realms/master/users/{USER}/reset-password"),
            )
            .expect("a body");
        assert_eq!(body["value"], issued.password.as_str());
        assert_eq!(body["temporary"], true);
        assert_eq!(body["credential_type"], "password");
        assert_eq!(issued.password.len(), PASSWORD_LENGTH);
    }

    #[tokio::test]
    async fn an_existing_user_with_the_role_is_reused_and_only_gets_a_new_password() {
        let mut world = World::new();
        world.existing_user = Some(json!({ "id": USER, "username": "Alice@Acme.test" }));
        world.realm_role = true;
        world.held_roles = json!([
            { "id": ROLE, "name": "autharie-admin" },
            { "id": REALM_ROLE, "name": "autharie-master-realm-admin" }
        ]);

        issue(&world, "master", EMAIL).await.expect("issued");

        let calls = world.calls();
        assert!(!calls.contains(&step("POST", "/realms/master/users")));
        assert!(
            !calls
                .iter()
                .any(|(method, path)| method == "POST" && path.contains("/roles/"))
        );
        assert_eq!(
            calls.last(),
            Some(&step(
                "PUT",
                &format!("/realms/master/users/{USER}/reset-password")
            ))
        );
    }

    #[tokio::test]
    async fn an_existing_user_without_the_role_is_given_it() {
        let mut world = World::new();
        world.existing_user = Some(json!({ "id": USER, "username": EMAIL }));

        issue(&world, "master", EMAIL).await.expect("issued");

        assert!(world.calls().contains(&step(
            "POST",
            &format!("/realms/master/users/{USER}/roles/{ROLE}")
        )));
    }

    /// FerrisKey lists a user's realms from the roles held on the `<realm>-realm` client:
    /// without one on `master-realm`, the admin does not see `master` in the switcher.
    #[tokio::test]
    async fn the_admin_also_gets_a_role_on_the_master_realm_client_with_manage_realm() {
        let world = World::new();

        issue(&world, "master", EMAIL).await.expect("issued");

        let created = world
            .body_of(
                Method::POST,
                &format!("/realms/master/clients/{REALM_CLIENT}/roles"),
            )
            .expect("a role on the client");
        assert_eq!(created["permissions"], json!(["manage_realm"]));
        assert!(world.calls().contains(&step(
            "POST",
            &format!("/realms/master/users/{USER}/roles/{REALM_ROLE}")
        )));
    }

    #[tokio::test]
    async fn the_role_on_the_master_realm_client_is_reused_and_not_created_twice() {
        let mut world = World::new();
        world.realm_role = true;

        issue(&world, "master", EMAIL).await.expect("issued");

        assert!(!world.calls().contains(&step(
            "POST",
            &format!("/realms/master/clients/{REALM_CLIENT}/roles")
        )));
    }

    #[tokio::test]
    async fn a_missing_master_realm_client_hands_out_nothing() {
        let mut world = World::new();
        world.realm_client = false;

        let failed = issue(&world, "master", EMAIL).await.unwrap_err();

        assert!(matches!(failed, AgentsError::Retry { .. }));
        assert!(
            !world
                .calls()
                .iter()
                .any(|(method, path)| method == "PUT" && path.ends_with("/reset-password"))
        );
    }

    #[tokio::test]
    async fn another_realm_than_master_is_refused_before_any_call() {
        let world = World::new();

        let refused = issue(&world, "customers", EMAIL).await.unwrap_err();

        assert!(matches!(refused, AgentsError::Rejected { .. }));
        assert!(world.calls().is_empty());
    }

    #[tokio::test]
    async fn a_password_that_could_not_be_set_hands_out_nothing() {
        let mut world = World::new();
        world.fail_on = Some((Method::PUT, "/reset-password"));

        let failed = issue(&world, "master", EMAIL).await.unwrap_err();

        assert!(matches!(failed, AgentsError::Retry { .. }));
    }

    #[test]
    fn two_temporary_passwords_differ_and_mix_cases_and_digits() {
        let first = temporary_password();
        let second = temporary_password();

        assert_ne!(first, second);
        assert!(first.chars().any(|c| c.is_ascii_uppercase()));
        assert!(first.chars().any(|c| c.is_ascii_lowercase()));
        assert!(first.chars().any(|c| c.is_ascii_digit()));
    }

    const FERRISKEY_SPECIALS: &str = "!@#$%^&*()_+-=[]{}|;':\"\",./<>?";

    #[test]
    fn every_temporary_password_passes_the_default_ferriskey_policy() {
        for _ in 0..1000 {
            let password = temporary_password();

            assert_eq!(password.chars().count(), PASSWORD_LENGTH);
            assert!(password.chars().any(|c| c.is_ascii_uppercase()));
            assert!(password.chars().any(|c| c.is_ascii_lowercase()));
            assert!(password.chars().any(|c| c.is_ascii_digit()));
            assert!(password.chars().any(|c| FERRISKEY_SPECIALS.contains(c)));
        }
    }

    #[test]
    fn the_specials_used_are_ones_ferriskey_counts() {
        for special in PASSWORD_SPECIALS {
            assert!(FERRISKEY_SPECIALS.contains(char::from(*special)));
        }
    }
}
