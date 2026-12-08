use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domain::agents::AgentsError;
use crate::domain::iam::result::{ApplicationCreated, ApplicationRef, IamResult};
use crate::domain::iam::{
    ApplicationKind, ApplicationName, ClientId, IamError, IamOperation, RedirectUri, WebOrigin,
};

use crate::infrastructure::ferriskey_agents::{
    Caller, client_path, failure, id_of, items, segment, text,
};
use crate::infrastructure::ferriskey_clients::next_page;
use crate::infrastructure::ferriskey_webhooks::{ApiFailure, ApiRequest, PAGE_LIMIT};

const SEARCH_PAGES: u32 = 10;
const SYSTEM_CLIENT: &str = "system";
const SYSTEM_MESSAGE: &str = "this application is managed by Autharie and cannot be deleted";

struct Entry<'a> {
    id: &'a str,
    value: &'a str,
}

struct Created {
    id: String,
    confidential: bool,
    reused: bool,
}

fn into_error(error: AgentsError) -> IamError {
    match error {
        AgentsError::Retry { message } => IamError::Retry { message },
        AgentsError::Rejected { message } => IamError::Rejected { message },
        AgentsError::NotFound => IamError::rejected("the realm or the application was not found"),
    }
}

fn malformed() -> IamError {
    IamError::rejected("FerrisKey answered an application in a shape the operator does not know")
}

async fn send<C: Caller>(caller: &C, request: ApiRequest) -> Result<Value, IamError> {
    caller
        .call(&request)
        .await
        .map_err(|error| into_error(failure(error)))
}

fn clients_path(realm: &str) -> Result<String, IamError> {
    Ok(format!(
        "/realms/{}/clients",
        segment(realm).map_err(into_error)?
    ))
}

fn one_path(realm: &str, id: &str) -> Result<String, IamError> {
    client_path(realm, id).map_err(into_error)
}

fn node(body: &Value) -> &Value {
    if body["data"].is_object() {
        &body["data"]
    } else {
        body
    }
}

fn create_request(
    realm: &str,
    name: &ApplicationName,
    client_id: &ClientId,
    kind: ApplicationKind,
) -> Result<ApiRequest, IamError> {
    Ok(
        ApiRequest::new(Method::POST, clients_path(realm)?).body(json!({
            "name": name.as_str(),
            "client_id": client_id.as_str(),
            "client_type": if kind.is_public() { "public" } else { "confidential" },
            "public_client": kind.is_public(),
            "enabled": true,
            "service_account_enabled": kind.is_service_account(),
            "require_pkce": kind.is_public(),
            "direct_access_grants_enabled": false,
        })),
    )
}

fn search_request(realm: &str, client_id: &ClientId, page: u32) -> Result<ApiRequest, IamError> {
    Ok(ApiRequest::new(Method::GET, clients_path(realm)?)
        .query("search", client_id.as_str())
        .query("page", page)
        .query("limit", PAGE_LIMIT))
}

fn entries(body: &Value) -> Vec<Entry<'_>> {
    items(body)
        .into_iter()
        .filter_map(|item| {
            Some(Entry {
                id: text(item, "id")?,
                value: text(item, "value")?,
            })
        })
        .collect()
}

async fn find_existing<C: Caller>(
    caller: &C,
    realm: &str,
    client_id: &ClientId,
) -> Result<Option<Value>, IamError> {
    let mut page = 1;

    for _ in 0..SEARCH_PAGES {
        let body = send(caller, search_request(realm, client_id, page)?).await?;
        if let Some(found) = items(&body)
            .into_iter()
            .find(|item| text(item, "client_id") == Some(client_id.as_str()))
        {
            return Ok(Some(found.clone()));
        }
        match next_page(&body) {
            Some(next) if next > page => page = next,
            _ => break,
        }
    }

    Ok(None)
}

async fn create_client<C: Caller>(
    caller: &C,
    realm: &str,
    name: &ApplicationName,
    kind: ApplicationKind,
    client_id: &ClientId,
) -> Result<Created, IamError> {
    match caller
        .call(&create_request(realm, name, client_id, kind)?)
        .await
    {
        Ok(body) => Ok(Created {
            id: id_of(node(&body), "a client").map_err(into_error)?,
            confidential: kind.is_confidential(),
            reused: false,
        }),
        Err(ApiFailure::Rejected { status: 409, .. }) => {
            let existing = find_existing(caller, realm, client_id)
                .await?
                .ok_or_else(|| IamError::rejected("this client id is already taken"))?;
            Ok(Created {
                id: text(&existing, "id").ok_or_else(malformed)?.to_string(),
                confidential: text(&existing, "client_type")
                    .map_or(kind.is_confidential(), |kind| kind == "confidential"),
                reused: true,
            })
        }
        Err(other) => Err(into_error(failure(other))),
    }
}

async fn current<C: Caller>(
    caller: &C,
    realm: &str,
    id: &str,
    resource: &str,
) -> Result<Value, IamError> {
    send(
        caller,
        ApiRequest::new(Method::GET, format!("{}/{resource}", one_path(realm, id)?)),
    )
    .await
}

fn post_request(
    realm: &str,
    id: &str,
    resource: &str,
    body: Value,
) -> Result<ApiRequest, IamError> {
    Ok(ApiRequest::new(Method::POST, format!("{}/{resource}", one_path(realm, id)?)).body(body))
}

fn delete_entry_request(
    realm: &str,
    id: &str,
    resource: &str,
    entry: &str,
) -> Result<ApiRequest, IamError> {
    let entry = segment(entry).map_err(into_error)?;
    Ok(ApiRequest::new(
        Method::DELETE,
        format!("{}/{resource}/{entry}", one_path(realm, id)?),
    ))
}

fn redirect_body(value: &str) -> Value {
    json!({ "value": value, "enabled": true })
}

fn origin_body(value: &str) -> Value {
    json!({ "value": value })
}

fn distinct<'a>(values: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut seen = Vec::new();
    for value in values {
        if !seen.contains(&value) {
            seen.push(value);
        }
    }
    seen
}

async fn add_missing<C: Caller>(
    caller: &C,
    realm: &str,
    id: &str,
    resource: &str,
    wanted: &[&str],
    known: &[Entry<'_>],
    body: fn(&str) -> Value,
) -> Result<(), IamError> {
    for value in wanted {
        if !known.iter().any(|entry| entry.value == *value) {
            send(caller, post_request(realm, id, resource, body(value))?).await?;
        }
    }
    Ok(())
}

async fn sync<C: Caller>(
    caller: &C,
    realm: &str,
    id: &str,
    resource: &str,
    wanted: &[&str],
    body: fn(&str) -> Value,
) -> Result<(), IamError> {
    let listed = current(caller, realm, id, resource).await?;
    let known = entries(&listed);
    add_missing(caller, realm, id, resource, wanted, &known, body).await?;
    for entry in known.iter().filter(|entry| !wanted.contains(&entry.value)) {
        send(caller, delete_entry_request(realm, id, resource, entry.id)?).await?;
    }
    Ok(())
}

async fn secret_of<C: Caller>(caller: &C, realm: &str, id: &str) -> Result<String, IamError> {
    let body = current(caller, realm, id, "client-secret").await?;

    text(&body, "client_secret")
        .or_else(|| text(&body["data"], "client_secret"))
        .filter(|secret| !secret.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| IamError::Retry {
            message: "FerrisKey answered a client without a secret".to_string(),
        })
}

async fn create<C: Caller>(
    caller: &C,
    realm: &str,
    name: &ApplicationName,
    kind: ApplicationKind,
    client_id: &ClientId,
    redirect_uris: &[RedirectUri],
    web_origins: &[WebOrigin],
) -> Result<ApplicationCreated, IamError> {
    let created = create_client(caller, realm, name, kind, client_id).await?;
    let redirects = distinct(redirect_uris.iter().map(RedirectUri::as_str));
    let origins = distinct(web_origins.iter().map(WebOrigin::as_str));

    for (resource, wanted, body) in [
        ("redirects", redirects, redirect_body as fn(&str) -> Value),
        ("web-origins", origins, origin_body),
    ] {
        if created.reused {
            let listed = current(caller, realm, &created.id, resource).await?;
            let known = entries(&listed);
            add_missing(caller, realm, &created.id, resource, &wanted, &known, body).await?;
        } else {
            add_missing(caller, realm, &created.id, resource, &wanted, &[], body).await?;
        }
    }

    let client_secret = if created.confidential {
        Some(secret_of(caller, realm, &created.id).await?)
    } else {
        None
    };

    Ok(ApplicationCreated {
        id: created.id,
        client_id: client_id.as_str().to_string(),
        client_secret,
    })
}

fn flag(value: &Value, key: &str) -> bool {
    value[key].as_bool().unwrap_or(false)
}

async fn client_of<C: Caller>(caller: &C, realm: &str, id: Uuid) -> Result<Value, IamError> {
    let body = send(
        caller,
        ApiRequest::new(Method::GET, one_path(realm, &id.hyphenated().to_string())?),
    )
    .await?;
    let client = node(&body);
    text(client, "id").ok_or_else(malformed)?;
    Ok(client.clone())
}

fn check_sets(
    client: &Value,
    redirect_uris: Option<&[RedirectUri]>,
    web_origins: Option<&[WebOrigin]>,
) -> Result<(), IamError> {
    let redirects = redirect_uris.unwrap_or_default();
    let origins = web_origins.unwrap_or_default();

    if flag(client, "service_account_enabled") {
        if !redirects.is_empty() || !origins.is_empty() {
            return Err(IamError::rejected(
                "a machine application takes no redirect URI or web origin",
            ));
        }
        return Ok(());
    }
    let confidential = text(client, "client_type") == Some("confidential");
    if confidential && redirects.iter().any(RedirectUri::is_custom_scheme) {
        return Err(IamError::rejected(
            "a confidential application takes no custom scheme redirect URI",
        ));
    }
    Ok(())
}

async fn update<C: Caller>(
    caller: &C,
    realm: &str,
    id: Uuid,
    name: Option<&ApplicationName>,
    enabled: Option<bool>,
    redirect_uris: Option<&[RedirectUri]>,
    web_origins: Option<&[WebOrigin]>,
) -> Result<(), IamError> {
    let text_id = id.hyphenated().to_string();
    if redirect_uris.is_some() || web_origins.is_some() {
        let client = client_of(caller, realm, id).await?;
        check_sets(&client, redirect_uris, web_origins)?;
    }

    let mut patch = json!({});
    if let Some(name) = name {
        patch["name"] = json!(name.as_str());
    }
    if let Some(enabled) = enabled {
        patch["enabled"] = json!(enabled);
    }
    if patch.as_object().is_some_and(|fields| !fields.is_empty()) {
        send(
            caller,
            ApiRequest::new(Method::PATCH, one_path(realm, &text_id)?).body(patch),
        )
        .await?;
    }

    if let Some(uris) = redirect_uris {
        let wanted = distinct(uris.iter().map(RedirectUri::as_str));
        sync(caller, realm, &text_id, "redirects", &wanted, redirect_body).await?;
    }
    if let Some(origins) = web_origins {
        let wanted = distinct(origins.iter().map(WebOrigin::as_str));
        sync(caller, realm, &text_id, "web-origins", &wanted, origin_body).await?;
    }
    Ok(())
}

async fn delete<C: Caller>(caller: &C, realm: &str, id: Uuid) -> Result<(), IamError> {
    let client = client_of(caller, realm, id).await?;
    match text(&client, "client_type") {
        Some(SYSTEM_CLIENT) => return Err(IamError::rejected(SYSTEM_MESSAGE)),
        Some(_) => {}
        None => return Err(malformed()),
    }
    send(
        caller,
        ApiRequest::new(
            Method::DELETE,
            one_path(realm, &id.hyphenated().to_string())?,
        ),
    )
    .await
    .map(|_| ())
}

fn reference(id: Uuid) -> IamResult {
    IamResult::ApplicationRef(ApplicationRef {
        id: id.hyphenated().to_string(),
    })
}

pub(super) async fn run<C: Caller>(
    caller: &C,
    realm: &str,
    operation: &IamOperation,
) -> Result<IamResult, IamError> {
    match operation {
        IamOperation::ApplicationsCreate {
            name,
            kind,
            client_id,
            redirect_uris,
            web_origins,
        } => create(
            caller,
            realm,
            name,
            *kind,
            client_id,
            redirect_uris,
            web_origins,
        )
        .await
        .map(IamResult::ApplicationCreated),
        IamOperation::ApplicationsUpdate {
            id,
            name,
            enabled,
            redirect_uris,
            web_origins,
        } => {
            update(
                caller,
                realm,
                *id,
                name.as_ref(),
                *enabled,
                redirect_uris.as_deref(),
                web_origins.as_deref(),
            )
            .await?;
            Ok(reference(*id))
        }
        IamOperation::ApplicationsDelete { id } => {
            delete(caller, realm, *id).await?;
            Ok(reference(*id))
        }
        _ => Err(IamError::rejected("not an application write")),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    const ID: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a44";
    const SECRET: &str = "client-secret-do-not-print";

    type Logged = (Method, String, Vec<(&'static str, String)>, Option<Value>);

    #[derive(Default)]
    struct State {
        clients: Vec<Value>,
        redirects: Vec<(String, String, String)>,
        origins: Vec<(String, String, String)>,
        counter: u32,
    }

    struct Fake {
        log: Mutex<Vec<Logged>>,
        state: Mutex<State>,
        down: bool,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                log: Mutex::new(Vec::new()),
                state: Mutex::new(State::default()),
                down: false,
            }
        }

        fn unreachable() -> Self {
            Self {
                down: true,
                ..Self::new()
            }
        }

        fn with_client(self, client: Value) -> Self {
            self.state.lock().unwrap().clients.push(client);
            self
        }

        fn with_redirects(self, client: &str, values: &[&str]) -> Self {
            {
                let mut state = self.state.lock().unwrap();
                for value in values {
                    state.counter += 1;
                    let id = format!("r{}", state.counter);
                    state
                        .redirects
                        .push((client.to_string(), id, (*value).to_string()));
                }
            }
            self
        }

        fn with_origins(self, client: &str, values: &[&str]) -> Self {
            {
                let mut state = self.state.lock().unwrap();
                for value in values {
                    state.counter += 1;
                    let id = format!("o{}", state.counter);
                    state
                        .origins
                        .push((client.to_string(), id, (*value).to_string()));
                }
            }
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

        fn bodies(&self) -> Vec<Option<Value>> {
            self.log
                .lock()
                .unwrap()
                .iter()
                .map(|call| call.3.clone())
                .collect()
        }

        fn listed(&self, resource: &str, client: &str) -> Vec<String> {
            let state = self.state.lock().unwrap();
            let rows = if resource == "redirects" {
                &state.redirects
            } else {
                &state.origins
            };
            rows.iter()
                .filter(|row| row.0 == client)
                .map(|row| row.2.clone())
                .collect()
        }

        fn client_count(&self) -> usize {
            self.state.lock().unwrap().clients.len()
        }
    }

    fn missing() -> ApiFailure {
        ApiFailure::Rejected {
            status: 404,
            message: "FerrisKey answered 404".to_string(),
        }
    }

    fn rows(rows: &[(String, String, String)], client: &str) -> Value {
        Value::Array(
            rows.iter()
                .filter(|row| row.0 == client)
                .map(|row| json!({ "id": row.1, "client_id": client, "value": row.2, "enabled": true }))
                .collect(),
        )
    }

    impl Caller for Fake {
        async fn call(&self, request: &ApiRequest) -> Result<Value, ApiFailure> {
            self.log.lock().unwrap().push((
                request.method.clone(),
                request.path.clone(),
                request.query.clone(),
                request.body.clone(),
            ));
            if self.down {
                return Err(ApiFailure::Retry("FerrisKey is unreachable".to_string()));
            }
            let path = request.path.clone();
            let parts: Vec<&str> = path.split('/').skip(3).collect();
            let mut state = self.state.lock().unwrap();
            let body = request.body.clone().unwrap_or(Value::Null);
            match (request.method.as_str(), parts.as_slice()) {
                ("POST", ["clients"]) => {
                    if state
                        .clients
                        .iter()
                        .any(|client| client["client_id"] == body["client_id"])
                    {
                        return Err(ApiFailure::Rejected {
                            status: 409,
                            message: "FerrisKey answered 409".to_string(),
                        });
                    }
                    state.counter += 1;
                    let mut client = body.clone();
                    client["id"] = json!(format!("c{}", state.counter));
                    state.clients.push(client.clone());
                    Ok(client)
                }
                ("GET", ["clients"]) => {
                    let term = request
                        .query
                        .iter()
                        .find(|(key, _)| *key == "search")
                        .map(|(_, value)| value.clone())
                        .unwrap_or_default();
                    let data: Vec<Value> = state
                        .clients
                        .iter()
                        .filter(|client| {
                            client["client_id"]
                                .as_str()
                                .is_some_and(|c| c.contains(&term))
                        })
                        .cloned()
                        .collect();
                    Ok(json!({ "data": data, "metadata": { "next_page": null } }))
                }
                ("GET", ["clients", _, "client-secret"]) => {
                    Ok(json!({ "data": { "client_secret": SECRET } }))
                }
                ("GET", ["clients", id, "redirects"]) => Ok(rows(&state.redirects, id)),
                ("GET", ["clients", id, "web-origins"]) => Ok(rows(&state.origins, id)),
                ("POST", ["clients", id, resource]) => {
                    state.counter += 1;
                    let row = (
                        (*id).to_string(),
                        format!("n{}", state.counter),
                        body["value"].as_str().unwrap().to_string(),
                    );
                    if *resource == "redirects" {
                        state.redirects.push(row);
                    } else {
                        state.origins.push(row);
                    }
                    Ok(json!({}))
                }
                ("DELETE", ["clients", _, resource, entry]) => {
                    let table = if *resource == "redirects" {
                        &mut state.redirects
                    } else {
                        &mut state.origins
                    };
                    table.retain(|row| row.1 != *entry);
                    Ok(json!({}))
                }
                (method, ["clients", id]) => {
                    let Some(position) = state.clients.iter().position(|c| c["id"] == *id) else {
                        return Err(missing());
                    };
                    match method {
                        "GET" => Ok(json!({ "data": state.clients[position].clone() })),
                        "PATCH" => {
                            for (key, value) in body.as_object().unwrap() {
                                state.clients[position][key] = value.clone();
                            }
                            Ok(json!({ "data": state.clients[position].clone() }))
                        }
                        _ => {
                            state.clients.remove(position);
                            Ok(json!({}))
                        }
                    }
                }
                _ => Err(missing()),
            }
        }
    }

    fn operation(body: Value) -> IamOperation {
        IamOperation::try_from(body.to_string().as_str()).unwrap()
    }

    fn create_op(kind: &str, redirects: &[&str], origins: &[&str]) -> IamOperation {
        operation(json!({
            "type": "applications.create",
            "name": "Billing",
            "kind": kind,
            "client_id": "billing-1a2b3c",
            "redirect_uris": redirects,
            "web_origins": origins,
        }))
    }

    fn calls(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(method, path)| ((*method).to_string(), (*path).to_string()))
            .collect()
    }

    fn sealed(result: &IamResult) -> Value {
        serde_json::from_slice(&result.to_json().unwrap()).unwrap()
    }

    fn existing(id: &str, client_type: &str, service_account: bool) -> Value {
        json!({
            "id": id,
            "client_id": format!("existing-{id}"),
            "client_type": client_type,
            "service_account_enabled": service_account,
            "public_client": client_type == "public",
            "name": "Old",
            "enabled": true,
        })
    }

    #[tokio::test]
    async fn spec_iam_applications_4_a_spa_posts_a_public_client_and_its_sets_and_has_no_secret() {
        let fake = Fake::new();

        let result = run(
            &fake,
            "acme",
            &create_op(
                "spa",
                &["https://app.acme.test/cb", "http://localhost:3000/cb"],
                &["https://app.acme.test"],
            ),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            calls(&[
                ("POST", "/clients"),
                ("POST", "/clients/c1/redirects"),
                ("POST", "/clients/c1/redirects"),
                ("POST", "/clients/c1/web-origins"),
            ])
        );
        let bodies = fake.bodies();
        assert_eq!(
            bodies[0],
            Some(json!({
                "name": "Billing",
                "client_id": "billing-1a2b3c",
                "client_type": "public",
                "public_client": true,
                "enabled": true,
                "service_account_enabled": false,
                "require_pkce": true,
                "direct_access_grants_enabled": false,
            }))
        );
        assert_eq!(
            bodies[1],
            Some(json!({ "value": "https://app.acme.test/cb", "enabled": true }))
        );
        assert_eq!(bodies[3], Some(json!({ "value": "https://app.acme.test" })));
        assert_eq!(
            sealed(&result),
            json!({ "id": "c1", "client_id": "billing-1a2b3c" })
        );
    }

    #[tokio::test]
    async fn spec_iam_applications_4_a_spa_without_redirects_makes_no_redirects_call() {
        let fake = Fake::new();

        run(&fake, "acme", &create_op("spa", &[], &[]))
            .await
            .unwrap();

        assert_eq!(fake.calls(), calls(&[("POST", "/clients")]));
    }

    #[tokio::test]
    async fn spec_iam_applications_6_an_empty_redirect_set_deletes_every_existing_one() {
        let fake = fake_with_app("public", false)
            .with_redirects(ID, &["https://a.test/cb", "https://b.test/cb"]);

        run(&fake, "acme", &update_op(json!({ "redirect_uris": [] })))
            .await
            .unwrap();

        assert!(fake.listed("redirects", ID).is_empty());
        let deletes = fake
            .calls()
            .iter()
            .filter(|(method, _)| method == "DELETE")
            .count();
        assert_eq!(deletes, 2);
    }

    #[tokio::test]
    async fn spec_iam_applications_4_a_native_takes_a_custom_scheme_and_is_public() {
        let fake = Fake::new();

        let result = run(
            &fake,
            "acme",
            &create_op("native", &["com.acme.app:/cb"], &[]),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            calls(&[("POST", "/clients"), ("POST", "/clients/c1/redirects")])
        );
        assert_eq!(fake.bodies()[0].as_ref().unwrap()["client_type"], "public");
        assert!(sealed(&result).get("client_secret").is_none());
    }

    #[tokio::test]
    async fn spec_iam_applications_4_a_web_client_is_confidential_and_answers_its_secret() {
        let fake = Fake::new();

        let result = run(
            &fake,
            "acme",
            &create_op("web", &["https://app.acme.test/cb"], &[]),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            calls(&[
                ("POST", "/clients"),
                ("POST", "/clients/c1/redirects"),
                ("GET", "/clients/c1/client-secret"),
            ])
        );
        let created = fake.bodies()[0].clone().unwrap();
        assert_eq!(created["client_type"], "confidential");
        assert_eq!(created["public_client"], false);
        assert_eq!(created["service_account_enabled"], false);
        assert_eq!(created["require_pkce"], false);
        assert_eq!(
            sealed(&result),
            json!({ "id": "c1", "client_id": "billing-1a2b3c", "client_secret": SECRET })
        );
    }

    #[tokio::test]
    async fn spec_iam_applications_4_an_m2m_is_a_service_account_with_no_redirect_and_a_secret() {
        let fake = Fake::new();

        let result = run(&fake, "acme", &create_op("m2m", &[], &[]))
            .await
            .unwrap();

        assert_eq!(
            fake.calls(),
            calls(&[("POST", "/clients"), ("GET", "/clients/c1/client-secret")])
        );
        let created = fake.bodies()[0].clone().unwrap();
        assert_eq!(created["client_type"], "confidential");
        assert_eq!(created["service_account_enabled"], true);
        assert_eq!(created["public_client"], false);
        assert_eq!(sealed(&result)["client_secret"], SECRET);
    }

    #[tokio::test]
    async fn spec_iam_applications_5_creating_twice_leaves_one_client_and_one_set() {
        let fake = Fake::new();
        let op = create_op(
            "web",
            &["https://app.acme.test/cb", "https://app.acme.test/cb2"],
            &["https://app.acme.test"],
        );

        let first = run(&fake, "acme", &op).await.unwrap();
        let before = fake.calls().len();
        let second = run(&fake, "acme", &op).await.unwrap();

        assert_eq!(fake.client_count(), 1);
        assert_eq!(fake.listed("redirects", "c1").len(), 2);
        assert_eq!(fake.listed("web-origins", "c1").len(), 1);
        assert_eq!(sealed(&first), sealed(&second));
        assert_eq!(
            fake.calls()[before..],
            calls(&[
                ("POST", "/clients"),
                ("GET", "/clients"),
                ("GET", "/clients/c1/redirects"),
                ("GET", "/clients/c1/web-origins"),
                ("GET", "/clients/c1/client-secret"),
            ])
        );
        let search = fake.log.lock().unwrap()[before + 1].2.clone();
        assert!(search.contains(&("search", "billing-1a2b3c".to_string())));
    }

    #[tokio::test]
    async fn spec_iam_applications_5_a_reused_client_gets_only_the_missing_entries() {
        let fake = Fake::new()
            .with_client(json!({
                "id": "c9", "client_id": "billing-1a2b3c", "client_type": "public"
            }))
            .with_redirects("c9", &["https://app.acme.test/cb"]);

        let result = run(
            &fake,
            "acme",
            &create_op(
                "spa",
                &["https://app.acme.test/cb", "https://app.acme.test/new"],
                &[],
            ),
        )
        .await
        .unwrap();

        assert_eq!(fake.client_count(), 1);
        assert_eq!(fake.listed("redirects", "c9").len(), 2);
        assert_eq!(
            sealed(&result),
            json!({ "id": "c9", "client_id": "billing-1a2b3c" })
        );
    }

    #[tokio::test]
    async fn spec_iam_applications_5_a_conflict_with_no_exact_match_is_rejected() {
        struct Conflict;
        impl Caller for Conflict {
            async fn call(&self, request: &ApiRequest) -> Result<Value, ApiFailure> {
                if request.method == Method::POST {
                    Err(ApiFailure::Rejected {
                        status: 409,
                        message: "FerrisKey answered 409".to_string(),
                    })
                } else {
                    Ok(json!({
                        "data": [{ "id": "c2", "client_id": "billing-1a2b3c-x" }],
                        "metadata": {}
                    }))
                }
            }
        }

        let refused = run(
            &Conflict,
            "acme",
            &create_op("spa", &["https://a.test/cb"], &[]),
        )
        .await
        .unwrap_err();

        assert!(matches!(refused, IamError::Rejected { .. }));
    }

    fn update_op(extra: Value) -> IamOperation {
        let mut body = json!({ "type": "applications.update", "id": ID });
        for (key, value) in extra.as_object().unwrap() {
            body[key] = value.clone();
        }
        operation(body)
    }

    fn fake_with_app(client_type: &str, service_account: bool) -> Fake {
        Fake::new().with_client(existing(ID, client_type, service_account))
    }

    #[tokio::test]
    async fn spec_iam_applications_4_an_update_of_name_and_enabled_is_one_patch() {
        let fake = fake_with_app("public", false);

        let result = run(
            &fake,
            "acme",
            &update_op(json!({ "name": " New ", "enabled": false })),
        )
        .await
        .unwrap();

        assert_eq!(fake.calls(), calls(&[("PATCH", &format!("/clients/{ID}"))]));
        assert_eq!(
            fake.bodies()[0],
            Some(json!({ "name": "New", "enabled": false }))
        );
        assert_eq!(sealed(&result), json!({ "id": ID }));
    }

    #[tokio::test]
    async fn spec_iam_applications_6_an_update_posts_the_missing_and_deletes_the_extra_only() {
        let fake = fake_with_app("public", false)
            .with_redirects(ID, &["https://keep.test/cb", "https://gone.test/cb"])
            .with_origins(ID, &["https://keep.test", "https://gone.test"]);

        run(
            &fake,
            "acme",
            &update_op(json!({
                "redirect_uris": ["https://keep.test/cb", "https://new.test/cb"],
                "web_origins": ["https://keep.test", "https://new.test"]
            })),
        )
        .await
        .unwrap();

        let base = format!("/clients/{ID}");
        assert_eq!(
            fake.calls(),
            calls(&[
                ("GET", &base),
                ("GET", &format!("{base}/redirects")),
                ("POST", &format!("{base}/redirects")),
                ("DELETE", &format!("{base}/redirects/r2")),
                ("GET", &format!("{base}/web-origins")),
                ("POST", &format!("{base}/web-origins")),
                ("DELETE", &format!("{base}/web-origins/o4")),
            ])
        );
        let mut redirects = fake.listed("redirects", ID);
        redirects.sort();
        assert_eq!(redirects, ["https://keep.test/cb", "https://new.test/cb"]);
        let mut origins = fake.listed("web-origins", ID);
        origins.sort();
        assert_eq!(origins, ["https://keep.test", "https://new.test"]);
    }

    #[tokio::test]
    async fn spec_iam_applications_6_an_unchanged_set_makes_no_write() {
        let fake = fake_with_app("public", false).with_redirects(ID, &["https://keep.test/cb"]);

        run(
            &fake,
            "acme",
            &update_op(json!({
                "redirect_uris": ["https://keep.test/cb", "https://keep.test/cb"]
            })),
        )
        .await
        .unwrap();

        assert!(fake.calls().iter().all(|(method, _)| method == "GET"));
    }

    #[tokio::test]
    async fn spec_iam_applications_6_the_kind_rules_hold_against_the_real_client() {
        let cases = [
            (
                fake_with_app("confidential", true),
                json!({ "redirect_uris": ["https://a.test/cb"] }),
            ),
            (
                fake_with_app("confidential", true),
                json!({ "web_origins": ["https://a.test"] }),
            ),
            (
                fake_with_app("confidential", false),
                json!({ "redirect_uris": ["com.acme:/cb"] }),
            ),
        ];

        for (fake, extra) in cases {
            let refused = run(&fake, "acme", &update_op(extra.clone()))
                .await
                .unwrap_err();

            assert!(matches!(refused, IamError::Rejected { .. }), "{extra}");
            assert_eq!(fake.calls().len(), 1, "{extra}");
        }
        let native = fake_with_app("public", false);
        run(
            &native,
            "acme",
            &update_op(json!({ "redirect_uris": ["com.acme:/cb"] })),
        )
        .await
        .unwrap();
        let service = fake_with_app("confidential", true);
        run(
            &service,
            "acme",
            &update_op(json!({ "redirect_uris": [], "web_origins": [] })),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn spec_iam_applications_7_a_system_client_is_never_deleted() {
        let fake = fake_with_app("system", false);

        let refused = run(
            &fake,
            "acme",
            &operation(json!({ "type": "applications.delete", "id": ID })),
        )
        .await
        .unwrap_err();

        assert_eq!(
            refused,
            IamError::rejected("this application is managed by Autharie and cannot be deleted")
        );
        assert_eq!(fake.calls(), calls(&[("GET", &format!("/clients/{ID}"))]));
        assert_eq!(fake.client_count(), 1);
    }

    #[tokio::test]
    async fn spec_iam_applications_4_an_ordinary_client_is_read_then_deleted() {
        let fake = fake_with_app("confidential", false);

        let result = run(
            &fake,
            "acme",
            &operation(json!({ "type": "applications.delete", "id": ID })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            calls(&[
                ("GET", &format!("/clients/{ID}")),
                ("DELETE", &format!("/clients/{ID}")),
            ])
        );
        assert_eq!(fake.client_count(), 0);
        assert_eq!(sealed(&result), json!({ "id": ID }));
    }

    #[tokio::test]
    async fn spec_iam_applications_4_failures_map_like_every_other_operation() {
        let gone = Fake::new();
        let down = Fake::unreachable();
        let delete = operation(json!({ "type": "applications.delete", "id": ID }));

        assert_eq!(
            run(&gone, "acme", &delete).await.unwrap_err(),
            IamError::rejected("the realm or the application was not found")
        );
        assert!(run(&down, "acme", &delete).await.unwrap_err().is_retry());
        assert!(
            run(&down, "acme", &create_op("m2m", &[], &[]))
                .await
                .unwrap_err()
                .is_retry()
        );
        assert!(matches!(
            run(&gone, "../x", &delete).await,
            Err(IamError::Rejected { .. })
        ));
    }

    #[tokio::test]
    async fn spec_iam_applications_8_the_secret_never_reaches_a_debug_line() {
        let fake = Fake::new();

        let result = run(&fake, "acme", &create_op("m2m", &[], &[]))
            .await
            .unwrap();

        let shown = format!("{result:?} {:#?}", result.clone());
        assert!(!shown.contains(SECRET), "{shown}");
        assert!(sealed(&result).to_string().contains(SECRET));
    }
}
