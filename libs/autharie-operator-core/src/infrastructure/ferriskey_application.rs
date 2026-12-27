use chrono::{DateTime, Duration, Utc};
use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domain::agents::AgentsError;
use crate::domain::iam::result::{ApplicationCreated, ApplicationRef, IamResult, SecretRevealed};
use crate::domain::iam::{
    ApplicationKind, ApplicationName, ClientId, IamError, IamOperation, RedirectEntry, RedirectUri,
    Setting, TokenLifetime, WebOrigin,
};

use crate::infrastructure::ferriskey_agents::{
    Caller, client_path, failure, id_of, items, segment, text,
};
use crate::infrastructure::ferriskey_clients::next_page;
use crate::infrastructure::ferriskey_webhooks::{ApiFailure, ApiRequest, PAGE_LIMIT};

const SEARCH_PAGES: u32 = 10;
const REUSE_WINDOW_MINUTES: i64 = 10;
const TAKEN_MESSAGE: &str = "this client ID is already used by another application";
const SYSTEM_CLIENT: &str = "system";
const BUILT_IN_CLIENT_IDS: [&str; 4] = [
    "admin-cli",
    "ferriskey-account",
    "security-admin-console",
    "ferriskey-admin",
];
const DELETE_MESSAGE: &str = "this application is managed by Autharie and cannot be deleted";
const EDIT_MESSAGE: &str = "this application is managed by Autharie and cannot be edited";
const REVEAL_MESSAGE: &str = "this application is managed by Autharie and cannot reveal its secret";

const NO_SECRET: &str = "this application has no secret";

struct Entry<'a> {
    id: &'a str,
    value: &'a str,
    enabled: bool,
}

struct Wanted<'a> {
    value: &'a str,
    enabled: Option<bool>,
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
            "public_client": matches!(kind, ApplicationKind::Spa),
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
                enabled: item["enabled"].as_bool().unwrap_or(true),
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

fn is_rerun(existing: &Value, name: &ApplicationName, now: DateTime<Utc>) -> bool {
    let same_name = text(existing, "name") == Some(name.as_str());
    let recent = text(existing, "created_at")
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .is_some_and(|created| {
            now.signed_duration_since(created) <= Duration::minutes(REUSE_WINDOW_MINUTES)
        });

    same_name && recent
}

async fn create_client<C: Caller>(
    caller: &C,
    realm: &str,
    name: &ApplicationName,
    kind: ApplicationKind,
    client_id: &ClientId,
    now: DateTime<Utc>,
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
                .filter(|existing| is_rerun(existing, name, now))
                .ok_or_else(|| IamError::rejected(TAKEN_MESSAGE))?;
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

fn wanted_entries(entries: &[RedirectEntry]) -> Vec<Wanted<'_>> {
    let mut wanted: Vec<Wanted<'_>> = Vec::with_capacity(entries.len());
    for entry in entries {
        if !wanted
            .iter()
            .any(|known| known.value == entry.value.as_str())
        {
            wanted.push(Wanted {
                value: entry.value.as_str(),
                enabled: Some(entry.enabled),
            });
        }
    }
    wanted
}

fn wanted_origins(origins: &[WebOrigin]) -> Vec<Wanted<'_>> {
    distinct(origins.iter().map(WebOrigin::as_str))
        .into_iter()
        .map(|value| Wanted {
            value,
            enabled: None,
        })
        .collect()
}

fn entry_body(wanted: &Wanted<'_>) -> Value {
    match wanted.enabled {
        Some(enabled) => json!({ "value": wanted.value, "enabled": enabled }),
        None => origin_body(wanted.value),
    }
}

fn toggle_request(
    realm: &str,
    id: &str,
    resource: &str,
    entry: &str,
    enabled: bool,
) -> Result<ApiRequest, IamError> {
    let entry = segment(entry).map_err(into_error)?;
    Ok(ApiRequest::new(
        Method::PUT,
        format!("{}/{resource}/{entry}", one_path(realm, id)?),
    )
    .body(json!({ "enabled": enabled })))
}

async fn sync<C: Caller>(
    caller: &C,
    realm: &str,
    id: &str,
    resource: &str,
    wanted: &[Wanted<'_>],
) -> Result<(), IamError> {
    let listed = current(caller, realm, id, resource).await?;
    let known = entries(&listed);

    for missing in wanted
        .iter()
        .filter(|wanted| !known.iter().any(|entry| entry.value == wanted.value))
    {
        send(
            caller,
            post_request(realm, id, resource, entry_body(missing))?,
        )
        .await?;
    }
    for entry in &known {
        let toggled = wanted
            .iter()
            .find(|wanted| wanted.value == entry.value)
            .and_then(|wanted| wanted.enabled)
            .filter(|enabled| *enabled != entry.enabled);
        if let Some(enabled) = toggled {
            send(
                caller,
                toggle_request(realm, id, resource, entry.id, enabled)?,
            )
            .await?;
        }
    }
    for entry in known
        .iter()
        .filter(|entry| !wanted.iter().any(|wanted| wanted.value == entry.value))
    {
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

struct NewApplication<'a> {
    name: &'a ApplicationName,
    kind: ApplicationKind,
    client_id: &'a ClientId,
    redirect_uris: &'a [RedirectUri],
    web_origins: &'a [WebOrigin],
}

async fn create<C: Caller>(
    caller: &C,
    realm: &str,
    wanted: &NewApplication<'_>,
    now: DateTime<Utc>,
) -> Result<ApplicationCreated, IamError> {
    let NewApplication {
        name,
        kind,
        client_id,
        redirect_uris,
        web_origins,
    } = *wanted;
    let created = create_client(caller, realm, name, kind, client_id, now).await?;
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

pub(super) fn is_built_in(realm: &str, client: &Value) -> bool {
    if text(client, "client_type") == Some(SYSTEM_CLIENT) {
        return true;
    }
    text(client, "client_id").is_some_and(|client_id| {
        BUILT_IN_CLIENT_IDS.contains(&client_id) || client_id.strip_suffix("-realm") == Some(realm)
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
    redirect_uris: Option<&[RedirectEntry]>,
    web_origins: Option<&[WebOrigin]>,
    post_logout_redirect_uris: Option<&[RedirectEntry]>,
) -> Result<(), IamError> {
    let post_logout = post_logout_redirect_uris.unwrap_or_default();
    let redirects = redirect_uris.unwrap_or_default();
    let origins = web_origins.unwrap_or_default();

    if flag(client, "service_account_enabled") {
        if !redirects.is_empty() || !origins.is_empty() || !post_logout.is_empty() {
            return Err(IamError::rejected(
                "a machine application takes no redirect URI, post logout redirect URI or web origin",
            ));
        }
        return Ok(());
    }
    let confidential = text(client, "client_type") == Some("confidential");
    if confidential && redirects.iter().any(|entry| entry.value.is_custom_scheme()) {
        return Err(IamError::rejected(
            "a confidential application takes no custom scheme redirect URI",
        ));
    }
    Ok(())
}

fn lifetime_field(change: Option<&Setting<TokenLifetime>>, client: &Value, key: &str) -> Value {
    match change {
        Some(Setting::Set(lifetime)) => json!(lifetime.seconds()),
        Some(Setting::Clear) => Value::Null,
        None => client[key]
            .as_i64()
            .map_or(Value::Null, |seconds| json!(seconds)),
    }
}

async fn update<C: Caller>(
    caller: &C,
    realm: &str,
    id: Uuid,
    operation: &IamOperation,
) -> Result<(), IamError> {
    let IamOperation::ApplicationsUpdate {
        name,
        enabled,
        consent_required,
        require_pkce,
        direct_access_grants_enabled,
        oauth_device_code_grant_enabled,
        access_token_lifetime,
        refresh_token_lifetime,
        id_token_lifetime,
        temporary_token_lifetime,
        backchannel_logout_uri,
        backchannel_logout_session_required,
        redirect_uris,
        post_logout_redirect_uris,
        web_origins,
        ..
    } = operation
    else {
        return Err(IamError::rejected("not an application update"));
    };
    let text_id = id.hyphenated().to_string();

    let flags = [
        ("enabled", *enabled),
        ("consent_required", *consent_required),
        ("require_pkce", *require_pkce),
        (
            "direct_access_grants_enabled",
            *direct_access_grants_enabled,
        ),
        (
            "oauth_device_code_grant_enabled",
            *oauth_device_code_grant_enabled,
        ),
        (
            "backchannel_logout_session_required",
            *backchannel_logout_session_required,
        ),
    ];
    let lifetimes = [
        ("access_token_lifetime", access_token_lifetime),
        ("refresh_token_lifetime", refresh_token_lifetime),
        ("id_token_lifetime", id_token_lifetime),
        ("temporary_token_lifetime", temporary_token_lifetime),
    ];
    let patches_client = name.is_some()
        || backchannel_logout_uri.is_some()
        || flags.iter().any(|(_, value)| value.is_some())
        || lifetimes.iter().any(|(_, value)| value.is_some());

    let client = client_of(caller, realm, id).await?;
    if is_built_in(realm, &client) {
        return Err(IamError::rejected(EDIT_MESSAGE));
    }
    check_sets(
        &client,
        redirect_uris.as_deref(),
        web_origins.as_deref(),
        post_logout_redirect_uris.as_deref(),
    )?;

    if patches_client {
        let mut patch = json!({});
        if let Some(name) = name {
            patch["name"] = json!(name.as_str());
        }
        for (key, value) in flags {
            if let Some(value) = value {
                patch[key] = json!(value);
            }
        }
        for (key, change) in lifetimes {
            patch[key] = lifetime_field(change.as_ref(), &client, key);
        }
        match backchannel_logout_uri {
            Some(Setting::Set(uri)) => patch["backchannel_logout_uri"] = json!(uri.as_str()),
            Some(Setting::Clear) => patch["backchannel_logout_uri"] = Value::Null,
            None => {}
        }
        send(
            caller,
            ApiRequest::new(Method::PATCH, one_path(realm, &text_id)?).body(patch),
        )
        .await?;
    }

    if let Some(entries) = redirect_uris {
        sync(
            caller,
            realm,
            &text_id,
            "redirects",
            &wanted_entries(entries),
        )
        .await?;
    }
    if let Some(entries) = post_logout_redirect_uris {
        sync(
            caller,
            realm,
            &text_id,
            "post-logout-redirects",
            &wanted_entries(entries),
        )
        .await?;
    }
    if let Some(origins) = web_origins {
        sync(
            caller,
            realm,
            &text_id,
            "web-origins",
            &wanted_origins(origins),
        )
        .await?;
    }
    Ok(())
}

async fn reveal_secret<C: Caller>(
    caller: &C,
    realm: &str,
    id: Uuid,
) -> Result<SecretRevealed, IamError> {
    let client = client_of(caller, realm, id).await?;
    if is_built_in(realm, &client) {
        return Err(IamError::rejected(REVEAL_MESSAGE));
    }
    if flag(&client, "public_client") || text(&client, "client_type") == Some("public") {
        return Err(IamError::rejected(NO_SECRET));
    }

    secret_of(caller, realm, &id.hyphenated().to_string())
        .await
        .map(|client_secret| SecretRevealed { client_secret })
}

async fn delete<C: Caller>(caller: &C, realm: &str, id: Uuid) -> Result<(), IamError> {
    let client = client_of(caller, realm, id).await?;
    if text(&client, "client_type").is_none() {
        return Err(malformed());
    }
    if is_built_in(realm, &client) {
        return Err(IamError::rejected(DELETE_MESSAGE));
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
    now: DateTime<Utc>,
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
            &NewApplication {
                name,
                kind: *kind,
                client_id,
                redirect_uris,
                web_origins,
            },
            now,
        )
        .await
        .map(IamResult::ApplicationCreated),
        IamOperation::ApplicationsUpdate { id, .. } => {
            update(caller, realm, *id, operation).await?;
            Ok(reference(*id))
        }
        IamOperation::ApplicationsRevealSecret { id } => reveal_secret(caller, realm, *id)
            .await
            .map(IamResult::SecretRevealed),
        IamOperation::ApplicationsDelete { id } => {
            delete(caller, realm, *id).await?;
            Ok(reference(*id))
        }
        _ => Err(IamError::rejected("not an application write")),
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;
    use std::sync::Mutex;

    use super::*;

    const ID: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a44";
    const CREATED_AT: &str = "2026-12-08T10:00:00Z";
    const SECRET: &str = "client-secret-do-not-print";

    fn at(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn after(minutes: i64) -> DateTime<Utc> {
        at(CREATED_AT) + Duration::minutes(minutes)
    }

    async fn run<C: Caller>(
        caller: &C,
        realm: &str,
        operation: &IamOperation,
    ) -> Result<IamResult, IamError> {
        super::run(caller, realm, operation, after(1)).await
    }

    type Logged = (Method, String, Vec<(&'static str, String)>, Option<Value>);

    #[derive(Default)]
    struct State {
        clients: Vec<Value>,
        redirects: Vec<(String, String, String)>,
        origins: Vec<(String, String, String)>,
        post_logout: Vec<(String, String, String)>,
        disabled: Vec<String>,
        counter: u32,
    }

    fn table<'a>(state: &'a mut State, resource: &str) -> &'a mut Vec<(String, String, String)> {
        match resource {
            "redirects" => &mut state.redirects,
            "post-logout-redirects" => &mut state.post_logout,
            _ => &mut state.origins,
        }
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

        fn with_disabled_redirect(self, client: &str, value: &str) -> Self {
            let slf = self.with_redirects(client, &[value]);
            {
                let mut state = slf.state.lock().unwrap();
                let id = state.redirects.last().unwrap().1.clone();
                state.disabled.push(id);
            }
            slf
        }

        fn with_post_logout(self, client: &str, values: &[&str]) -> Self {
            {
                let mut state = self.state.lock().unwrap();
                for value in values {
                    state.counter += 1;
                    let id = format!("l{}", state.counter);
                    state
                        .post_logout
                        .push((client.to_string(), id, (*value).to_string()));
                }
            }
            self
        }

        fn enabled_of(&self, client: &str, value: &str) -> Option<bool> {
            let state = self.state.lock().unwrap();
            state
                .redirects
                .iter()
                .chain(state.post_logout.iter())
                .find(|row| row.0 == client && row.2 == value)
                .map(|row| !state.disabled.contains(&row.1))
        }

        fn calls(&self) -> Vec<(String, String)> {
            self.log
                .lock()
                .unwrap()
                .iter()
                .map(|(method, path, _, _)| {
                    (
                        method.to_string(),
                        path.trim_start_matches("/realms/acme")
                            .trim_start_matches("/realms/master")
                            .to_string(),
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
            let rows = match resource {
                "redirects" => &state.redirects,
                "post-logout-redirects" => &state.post_logout,
                _ => &state.origins,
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

    fn rows(rows: &[(String, String, String)], client: &str, disabled: &[String]) -> Value {
        Value::Array(
            rows.iter()
                .filter(|row| row.0 == client)
                .map(|row| {
                    json!({
                        "id": row.1,
                        "client_id": client,
                        "value": row.2,
                        "enabled": !disabled.contains(&row.1)
                    })
                })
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
                    client["created_at"] = json!(CREATED_AT);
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
                ("GET", ["clients", id, "redirects"]) => {
                    Ok(rows(&state.redirects, id, &state.disabled))
                }
                ("GET", ["clients", id, "post-logout-redirects"]) => {
                    Ok(rows(&state.post_logout, id, &state.disabled))
                }
                ("GET", ["clients", id, "web-origins"]) => {
                    Ok(rows(&state.origins, id, &state.disabled))
                }
                ("POST", ["clients", id, resource]) => {
                    state.counter += 1;
                    let row_id = format!("n{}", state.counter);
                    if body["enabled"] == json!(false) {
                        state.disabled.push(row_id.clone());
                    }
                    let row = (
                        (*id).to_string(),
                        row_id,
                        body["value"].as_str().unwrap().to_string(),
                    );
                    table(&mut state, resource).push(row);
                    Ok(json!({}))
                }
                ("PUT", ["clients", _, _, entry]) => {
                    let enabled = body["enabled"].as_bool().unwrap();
                    state.disabled.retain(|id| id != entry);
                    if !enabled {
                        state.disabled.push((*entry).to_string());
                    }
                    Ok(json!({}))
                }
                ("DELETE", ["clients", _, resource, entry]) => {
                    table(&mut state, resource).retain(|row| row.1 != *entry);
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
        IamOperation::from_str(body.to_string().as_str()).unwrap()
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
        let created = fake.bodies()[0].clone().unwrap();
        assert_eq!(created["client_type"], "public");
        assert_eq!(created["public_client"], false);
        assert_eq!(created["service_account_enabled"], false);
        assert_eq!(created["require_pkce"], true);
        assert_eq!(created["direct_access_grants_enabled"], false);
        assert!(sealed(&result).get("client_secret").is_none());
    }

    #[tokio::test]
    async fn spec_iam_applications_4_spa_and_native_differ_on_public_client() {
        let spa = Fake::new();
        let native = Fake::new();

        run(&spa, "acme", &create_op("spa", &[], &[]))
            .await
            .unwrap();
        run(&native, "acme", &create_op("native", &[], &[]))
            .await
            .unwrap();

        let spa = spa.bodies()[0].clone().unwrap();
        let native = native.bodies()[0].clone().unwrap();
        assert_eq!(spa["client_type"], native["client_type"]);
        assert_eq!(spa["public_client"], true);
        assert_eq!(native["public_client"], false);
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
                "id": "c9", "client_id": "billing-1a2b3c", "client_type": "public",
                "name": "Billing", "created_at": CREATED_AT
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

    fn taken(name: &str, created_at: Value) -> Fake {
        Fake::new().with_client(json!({
            "id": "c9", "client_id": "billing-1a2b3c", "client_type": "public",
            "name": name, "created_at": created_at
        }))
    }

    async fn create_at(fake: &Fake, now: DateTime<Utc>) -> Result<IamResult, IamError> {
        super::run(
            fake,
            "acme",
            &create_op("spa", &["https://a.test/cb"], &[]),
            now,
        )
        .await
    }

    fn already_used(result: Result<IamResult, IamError>) -> bool {
        matches!(
            result,
            Err(IamError::Rejected { ref message })
                if message == "this client ID is already used by another application"
        )
    }

    #[tokio::test]
    async fn spec_iam_applications_5_a_taken_client_id_is_reused_within_ten_minutes_with_the_same_name()
     {
        let fake = taken("Billing", json!(CREATED_AT));

        let result = create_at(&fake, after(10)).await.unwrap();

        assert_eq!(fake.client_count(), 1);
        assert_eq!(
            sealed(&result),
            json!({ "id": "c9", "client_id": "billing-1a2b3c" })
        );
    }

    #[tokio::test]
    async fn spec_iam_applications_5_a_taken_client_id_with_another_name_is_refused() {
        let fake = taken("Other", json!(CREATED_AT));

        let result = create_at(&fake, after(1)).await;

        assert!(already_used(result));
        assert!(
            fake.calls()
                .iter()
                .all(|(method, path)| !(method == "POST" && path != "/clients"))
        );
    }

    #[tokio::test]
    async fn spec_iam_applications_5_a_taken_client_id_older_than_ten_minutes_is_refused() {
        let fake = taken("Billing", json!(CREATED_AT));

        let result = create_at(&fake, after(11)).await;

        assert!(already_used(result));
    }

    #[tokio::test]
    async fn spec_iam_applications_5_a_taken_client_id_with_no_readable_creation_time_is_refused() {
        for created_at in [Value::Null, json!("yesterday")] {
            let fake = taken("Billing", created_at);

            assert!(already_used(create_at(&fake, after(1)).await));
        }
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

    fn redirect(value: &str) -> Value {
        json!({ "value": value, "enabled": true })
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
    async fn spec_iam_applications_4_an_update_of_name_and_enabled_is_one_patch_that_keeps_the_lifetimes()
     {
        let fake = fake_with_app("public", false);

        let result = run(
            &fake,
            "acme",
            &update_op(json!({ "name": " New ", "enabled": false })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.calls(),
            calls(&[
                ("GET", &format!("/clients/{ID}")),
                ("PATCH", &format!("/clients/{ID}")),
            ])
        );
        assert_eq!(
            fake.bodies()[1],
            Some(json!({
                "name": "New",
                "enabled": false,
                "access_token_lifetime": null,
                "refresh_token_lifetime": null,
                "id_token_lifetime": null,
                "temporary_token_lifetime": null
            }))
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
                "redirect_uris": [redirect("https://keep.test/cb"), redirect("https://new.test/cb")],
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
                "redirect_uris": [redirect("https://keep.test/cb"), redirect("https://keep.test/cb")]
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
                json!({ "redirect_uris": [redirect("https://a.test/cb")] }),
            ),
            (
                fake_with_app("confidential", true),
                json!({ "web_origins": ["https://a.test"] }),
            ),
            (
                fake_with_app("confidential", true),
                json!({ "post_logout_redirect_uris": [redirect("https://a.test/bye")] }),
            ),
            (
                fake_with_app("confidential", false),
                json!({ "redirect_uris": [redirect("com.acme:/cb")] }),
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
            &update_op(json!({ "redirect_uris": [redirect("com.acme:/cb")] })),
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

    fn named(client_id: &str, client_type: &str) -> Value {
        json!({ "id": ID, "client_id": client_id, "client_type": client_type })
    }

    #[test]
    fn spec_iam_applications_10_the_built_in_clients_are_the_system_ones_and_the_named_ones() {
        for client_id in [
            "admin-cli",
            "ferriskey-account",
            "security-admin-console",
            "ferriskey-admin",
            "master-realm",
        ] {
            assert!(
                is_built_in("master", &named(client_id, "public")),
                "{client_id}"
            );
        }
        assert!(is_built_in("master", &named("anything", "system")));
        assert!(!is_built_in("master", &named("billing", "public")));
        assert!(!is_built_in(
            "master",
            &named("billing-realm", "confidential")
        ));
        assert!(!is_built_in("master", &json!({ "id": ID })));
    }

    #[test]
    fn spec_iam_applications_10_the_realm_client_is_built_in_only_in_its_own_realm() {
        assert!(is_built_in("acme", &named("acme-realm", "confidential")));
        assert!(!is_built_in("acme", &named("master-realm", "confidential")));
        assert!(!is_built_in("master", &named("acme-realm", "confidential")));
    }

    #[tokio::test]
    async fn spec_iam_applications_11_a_built_in_client_is_never_deleted() {
        for client_id in ["admin-cli", "master-realm"] {
            let fake = Fake::new().with_client(named(client_id, "public"));

            let refused = run(
                &fake,
                "master",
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
    }

    #[tokio::test]
    async fn spec_iam_applications_11_a_client_named_like_another_realm_is_deleted() {
        let fake = Fake::new().with_client(named("master-realm", "public"));

        run(
            &fake,
            "acme",
            &operation(json!({ "type": "applications.delete", "id": ID })),
        )
        .await
        .unwrap();

        assert_eq!(fake.client_count(), 0);
    }

    #[tokio::test]
    async fn spec_iam_applications_12_a_built_in_client_is_never_edited() {
        for client in [
            named("security-admin-console", "public"),
            named("master-realm", "system"),
            named("master-realm", "confidential"),
        ] {
            let fake = Fake::new().with_client(client);

            let refused = run(
                &fake,
                "master",
                &update_op(json!({ "name": "Renamed", "enabled": false })),
            )
            .await
            .unwrap_err();

            assert_eq!(
                refused,
                IamError::rejected("this application is managed by Autharie and cannot be edited")
            );
            assert_eq!(fake.calls(), calls(&[("GET", &format!("/clients/{ID}"))]));
        }
    }

    #[tokio::test]
    async fn spec_iam_applications_12_a_list_only_update_of_a_built_in_client_is_refused() {
        let fake = Fake::new().with_client(named("admin-cli", "public"));

        let refused = run(
            &fake,
            "master",
            &update_op(json!({ "redirect_uris": [{ "value": "https://a.example.com/cb" }] })),
        )
        .await
        .unwrap_err();

        assert!(matches!(refused, IamError::Rejected { .. }));
        assert_eq!(fake.calls(), calls(&[("GET", &format!("/clients/{ID}"))]));
    }

    #[tokio::test]
    async fn spec_iam_applications_13_a_built_in_client_never_reveals_its_secret() {
        for client in [
            named("master-realm", "confidential"),
            named("whatever", "system"),
            named("admin-cli", "public"),
        ] {
            let fake = Fake::new().with_client(client);

            let refused = run(&fake, "master", &reveal_op()).await.unwrap_err();

            assert_eq!(
                refused,
                IamError::rejected(
                    "this application is managed by Autharie and cannot reveal its secret"
                )
            );
            assert_eq!(fake.calls(), calls(&[("GET", &format!("/clients/{ID}"))]));
        }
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

    fn lifetimes_app() -> Fake {
        let mut client = existing(ID, "public", false);
        client["access_token_lifetime"] = json!(300);
        client["refresh_token_lifetime"] = json!(900);
        client["id_token_lifetime"] = json!(60);
        Fake::new().with_client(client)
    }

    fn paths(fake: &Fake) -> Vec<String> {
        fake.calls().into_iter().map(|(_, path)| path).collect()
    }

    #[tokio::test]
    async fn spec_iam_application_detail_5_toggling_a_redirect_is_a_single_put() {
        let fake = fake_with_app("public", false).with_redirects(ID, &["https://a.test/cb"]);

        run(
            &fake,
            "acme",
            &update_op(json!({
                "redirect_uris": [{ "value": "https://a.test/cb", "enabled": false }]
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
                ("PUT", &format!("{base}/redirects/r1")),
            ])
        );
        assert_eq!(fake.bodies()[2], Some(json!({ "enabled": false })));
        assert_eq!(fake.enabled_of(ID, "https://a.test/cb"), Some(false));
    }

    #[tokio::test]
    async fn spec_iam_application_detail_5_a_set_is_posted_then_put_then_deleted() {
        let fake = fake_with_app("public", false)
            .with_redirects(ID, &["https://keep.test/cb", "https://gone.test/cb"])
            .with_disabled_redirect(ID, "https://off.test/cb");

        run(
            &fake,
            "acme",
            &update_op(json!({
                "redirect_uris": [
                    { "value": "https://keep.test/cb" },
                    { "value": "https://off.test/cb" },
                    { "value": "https://new.test/cb", "enabled": false }
                ]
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
                ("PUT", &format!("{base}/redirects/r3")),
                ("DELETE", &format!("{base}/redirects/r2")),
            ])
        );
        assert_eq!(
            fake.bodies()[2],
            Some(json!({ "value": "https://new.test/cb", "enabled": false }))
        );
        assert_eq!(fake.enabled_of(ID, "https://keep.test/cb"), Some(true));
        assert_eq!(fake.enabled_of(ID, "https://off.test/cb"), Some(true));
        assert_eq!(fake.enabled_of(ID, "https://new.test/cb"), Some(false));
        assert_eq!(fake.enabled_of(ID, "https://gone.test/cb"), None);
    }

    #[tokio::test]
    async fn spec_iam_application_detail_6_web_origins_post_the_missing_and_delete_the_extra_only()
    {
        let fake = fake_with_app("public", false)
            .with_origins(ID, &["https://keep.test", "https://gone.test"]);

        run(
            &fake,
            "acme",
            &update_op(json!({ "web_origins": ["https://keep.test", "https://new.test"] })),
        )
        .await
        .unwrap();

        let base = format!("/clients/{ID}");
        assert_eq!(
            fake.calls(),
            calls(&[
                ("GET", &base),
                ("GET", &format!("{base}/web-origins")),
                ("POST", &format!("{base}/web-origins")),
                ("DELETE", &format!("{base}/web-origins/o2")),
            ])
        );
        assert_eq!(
            fake.bodies()[2],
            Some(json!({ "value": "https://new.test" }))
        );
        let mut origins = fake.listed("web-origins", ID);
        origins.sort();
        assert_eq!(origins, ["https://keep.test", "https://new.test"]);
    }

    #[tokio::test]
    async fn spec_iam_application_detail_6_post_logout_redirects_use_their_own_path() {
        let fake = fake_with_app("public", false)
            .with_post_logout(ID, &["https://gone.test/bye"])
            .with_redirects(ID, &["https://untouched.test/cb"]);

        run(
            &fake,
            "acme",
            &update_op(json!({
                "post_logout_redirect_uris": [{ "value": "https://new.test/bye" }]
            })),
        )
        .await
        .unwrap();

        let base = format!("/clients/{ID}");
        assert_eq!(
            fake.calls(),
            calls(&[
                ("GET", &base),
                ("GET", &format!("{base}/post-logout-redirects")),
                ("POST", &format!("{base}/post-logout-redirects")),
                ("DELETE", &format!("{base}/post-logout-redirects/l1")),
            ])
        );
        assert_eq!(
            fake.bodies()[2],
            Some(json!({ "value": "https://new.test/bye", "enabled": true }))
        );
        assert_eq!(fake.listed("redirects", ID), ["https://untouched.test/cb"]);
    }

    #[tokio::test]
    async fn spec_iam_application_detail_7_lifetimes_alone_make_one_patch_and_no_list_call() {
        let fake = lifetimes_app();

        run(
            &fake,
            "acme",
            &update_op(json!({
                "access_token_lifetime": 600,
                "temporary_token_lifetime": null
            })),
        )
        .await
        .unwrap();

        let base = format!("/clients/{ID}");
        assert_eq!(fake.calls(), calls(&[("GET", &base), ("PATCH", &base)]));
        assert_eq!(
            fake.bodies()[1],
            Some(json!({
                "access_token_lifetime": 600,
                "refresh_token_lifetime": 900,
                "id_token_lifetime": 60,
                "temporary_token_lifetime": null
            }))
        );
    }

    #[tokio::test]
    async fn spec_iam_application_detail_7_a_null_lifetime_clears_and_the_others_stay() {
        let fake = lifetimes_app();

        run(
            &fake,
            "acme",
            &update_op(json!({ "refresh_token_lifetime": null })),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.bodies()[1],
            Some(json!({
                "access_token_lifetime": 300,
                "refresh_token_lifetime": null,
                "id_token_lifetime": 60,
                "temporary_token_lifetime": null
            }))
        );
    }

    #[tokio::test]
    async fn spec_iam_application_detail_7_the_other_client_fields_go_in_the_same_patch() {
        let fake = lifetimes_app();

        run(
            &fake,
            "acme",
            &update_op(json!({
                "consent_required": true,
                "require_pkce": false,
                "direct_access_grants_enabled": true,
                "oauth_device_code_grant_enabled": true,
                "backchannel_logout_uri": "https://a.test/logout",
                "backchannel_logout_session_required": true
            })),
        )
        .await
        .unwrap();

        let patches = fake
            .calls()
            .iter()
            .filter(|(method, _)| method == "PATCH")
            .count();
        assert_eq!(patches, 1);
        let body = fake.bodies()[1].clone().unwrap();
        assert_eq!(body["consent_required"], true);
        assert_eq!(body["require_pkce"], false);
        assert_eq!(body["direct_access_grants_enabled"], true);
        assert_eq!(body["oauth_device_code_grant_enabled"], true);
        assert_eq!(body["backchannel_logout_uri"], "https://a.test/logout");
        assert_eq!(body["backchannel_logout_session_required"], true);
        assert!(body.get("name").is_none());
        assert!(body.get("enabled").is_none());

        run(
            &fake,
            "acme",
            &update_op(json!({ "backchannel_logout_uri": null })),
        )
        .await
        .unwrap();
        let cleared = fake.bodies().last().unwrap().clone().unwrap();
        assert_eq!(cleared["backchannel_logout_uri"], Value::Null);
        assert!(
            cleared
                .as_object()
                .unwrap()
                .contains_key("backchannel_logout_uri")
        );
    }

    #[tokio::test]
    async fn spec_iam_application_detail_5_lists_alone_make_no_patch() {
        let fake = fake_with_app("public", false).with_redirects(ID, &["https://a.test/cb"]);

        run(
            &fake,
            "acme",
            &update_op(json!({
                "redirect_uris": [{ "value": "https://a.test/cb", "enabled": false }]
            })),
        )
        .await
        .unwrap();

        assert!(fake.calls().iter().all(|(method, _)| method != "PATCH"));
        assert!(
            paths(&fake)
                .iter()
                .all(|path| !path.ends_with("web-origins"))
        );
    }

    fn reveal_op() -> IamOperation {
        operation(json!({ "type": "applications.reveal_secret", "id": ID }))
    }

    #[tokio::test]
    async fn spec_iam_application_detail_8_the_secret_of_a_public_client_is_refused() {
        for client in [existing(ID, "public", false), {
            let mut odd = existing(ID, "confidential", false);
            odd["public_client"] = json!(true);
            odd
        }] {
            let fake = Fake::new().with_client(client);

            let refused = run(&fake, "acme", &reveal_op()).await.unwrap_err();

            assert_eq!(
                refused,
                IamError::rejected("this application has no secret")
            );
            assert_eq!(fake.calls(), calls(&[("GET", &format!("/clients/{ID}"))]));
        }
    }

    #[tokio::test]
    async fn spec_iam_application_detail_8_the_secret_of_a_confidential_client_is_answered() {
        for service_account in [false, true] {
            let fake = fake_with_app("confidential", service_account);

            let result = run(&fake, "acme", &reveal_op()).await.unwrap();

            assert_eq!(
                fake.calls(),
                calls(&[
                    ("GET", &format!("/clients/{ID}")),
                    ("GET", &format!("/clients/{ID}/client-secret")),
                ])
            );
            assert_eq!(sealed(&result), json!({ "client_secret": SECRET }));
        }
    }

    #[tokio::test]
    async fn spec_iam_application_detail_8_a_reveal_fails_like_every_other_operation() {
        let gone = Fake::new();
        let down = Fake::unreachable();

        assert_eq!(
            run(&gone, "acme", &reveal_op()).await.unwrap_err(),
            IamError::rejected("the realm or the application was not found")
        );
        assert!(
            run(&down, "acme", &reveal_op())
                .await
                .unwrap_err()
                .is_retry()
        );
        assert!(matches!(
            run(&gone, "../x", &reveal_op()).await,
            Err(IamError::Rejected { .. })
        ));
    }

    #[tokio::test]
    async fn spec_iam_application_detail_9_a_revealed_secret_never_reaches_a_debug_line() {
        let fake = fake_with_app("confidential", false);

        let result = run(&fake, "acme", &reveal_op()).await.unwrap();

        let shown = format!("{result:?} {:#?}", result.clone());
        assert!(!shown.contains(SECRET), "{shown}");
        assert!(sealed(&result).to_string().contains(SECRET));
    }

    #[tokio::test]
    async fn spec_iam_application_detail_3_an_update_of_a_missing_application_is_rejected() {
        let gone = Fake::new();
        let down = Fake::unreachable();
        let op = update_op(json!({ "access_token_lifetime": 60 }));

        assert_eq!(
            run(&gone, "acme", &op).await.unwrap_err(),
            IamError::rejected("the realm or the application was not found")
        );
        assert!(run(&down, "acme", &op).await.unwrap_err().is_retry());
    }
}
