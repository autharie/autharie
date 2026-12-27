use reqwest::Method;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::domain::iam::result::{Done, IamResult, ThemeEntry, ThemeList, ThemePack, ThemeRef};
use crate::domain::iam::{
    IamError, IamOperation, PageTree, PortalPageType, ThemeName, ThemeTokens,
};

use crate::infrastructure::ferriskey_agents::{Caller, items};
use crate::infrastructure::ferriskey_clients::next_page;
use crate::infrastructure::ferriskey_portal_page::{
    malformed, node, portal_path, put_page, send, send_to_theme, theme_failure, theme_path,
};
use crate::infrastructure::ferriskey_webhooks::{ApiFailure, ApiRequest};

const MAX_THEMES: usize = 10;
const LIST_LIMIT: u32 = 100;
const MAX_LIST_PAGES: u32 = 20;
const MAX_PACK_PAGES_BYTES: usize = 400 * 1024;
const NO_BUILT_IN_ROUTE: &str = "This FerrisKey version cannot go back to its built-in pages.";
const LIVE_THEME_KEPT: &str = "The live theme cannot be deleted.";
const SECTIONS: [&str; 5] = ["colors", "darkColors", "fonts", "borders", "spacing"];

struct Stored {
    id: Uuid,
    name: String,
    layout_id: Value,
    config: Value,
    pages: Value,
}

impl Stored {
    fn read(found: &Value) -> Result<Self, IamError> {
        Ok(Self {
            id: found["id"]
                .as_str()
                .and_then(|id| Uuid::parse_str(id).ok())
                .ok_or_else(malformed)?,
            name: found["name"].as_str().ok_or_else(malformed)?.to_string(),
            layout_id: found["layout_id"].clone(),
            config: if found["config"].is_object() {
                found["config"].clone()
            } else {
                json!({})
            },
            pages: if found["pages"].is_object() {
                found["pages"].clone()
            } else {
                return Err(malformed());
            },
        })
    }

    fn tree(&self, page_type: PortalPageType) -> Option<PageTree> {
        PageTree::stored(&self.pages[page_type.theme_key()])
    }

    fn customised_pages(&self) -> Vec<PortalPageType> {
        PortalPageType::ALL
            .into_iter()
            .filter(|page_type| self.tree(*page_type).is_some())
            .collect()
    }
}

async fn read_theme<C: Caller>(
    caller: &C,
    realm: &str,
    theme_id: Uuid,
) -> Result<Stored, IamError> {
    let body = send_to_theme(
        caller,
        ApiRequest::new(Method::GET, theme_path(realm, theme_id)?),
    )
    .await?;

    Stored::read(node(&body))
}

async fn all_themes<C: Caller>(caller: &C, realm: &str) -> Result<Vec<Stored>, IamError> {
    let mut themes = Vec::new();
    let mut page = 1;

    for _ in 0..MAX_LIST_PAGES {
        let body = send(
            caller,
            ApiRequest::new(Method::GET, format!("{}/themes", portal_path(realm)?))
                .query("page", page)
                .query("limit", LIST_LIMIT),
        )
        .await?;
        for item in items(&body) {
            themes.push(Stored::read(item)?);
        }
        match next_page(&body) {
            Some(next) if next > page => page = next,
            _ => return Ok(themes),
        }
    }

    Err(malformed())
}

async fn active_theme<C: Caller>(caller: &C, realm: &str) -> Result<Option<Uuid>, IamError> {
    let body = send(
        caller,
        ApiRequest::new(Method::GET, format!("{}/active", portal_path(realm)?))
            .query("page_type", PortalPageType::Login.as_str()),
    )
    .await?;

    match node(&body).get("theme_id") {
        Some(Value::Null) => Ok(None),
        Some(Value::String(id)) => Uuid::parse_str(id).map(Some).map_err(|_| malformed()),
        _ => Err(malformed()),
    }
}

async fn list<C: Caller>(caller: &C, realm: &str) -> Result<ThemeList, IamError> {
    let themes = all_themes(caller, realm).await?;
    let active = active_theme(caller, realm).await?;

    Ok(ThemeList {
        active_theme_id: active.map(|id| id.hyphenated().to_string()),
        items: themes
            .into_iter()
            .map(|theme| ThemeEntry {
                id: theme.id.hyphenated().to_string(),
                name: theme.name.clone(),
                live: active == Some(theme.id),
                customised_pages: theme
                    .customised_pages()
                    .into_iter()
                    .map(|page_type| page_type.as_str().to_string())
                    .collect(),
                tokens: theme.config,
            })
            .collect(),
    })
}

async fn get<C: Caller>(caller: &C, realm: &str, theme_id: Uuid) -> Result<ThemePack, IamError> {
    let theme = read_theme(caller, realm, theme_id).await?;
    let active = active_theme(caller, realm).await?;

    let mut pages = Map::new();
    let mut omitted_pages = Vec::new();
    let mut customised_pages = Vec::new();
    let mut size = 0;
    for page_type in theme.customised_pages() {
        customised_pages.push(page_type.as_str().to_string());
        let tree = theme.tree(page_type).ok_or_else(malformed)?;
        let weight = serde_json::to_vec(tree.as_value())
            .map_err(|_| malformed())?
            .len();
        if omitted_pages.is_empty() && size + weight <= MAX_PACK_PAGES_BYTES {
            size += weight;
            pages.insert(page_type.as_str().to_string(), tree.as_value().clone());
        } else {
            omitted_pages.push(page_type.as_str().to_string());
        }
    }

    Ok(ThemePack {
        id: theme.id.hyphenated().to_string(),
        name: theme.name,
        tokens: theme.config,
        live: active == Some(theme.id),
        customised_pages,
        pages,
        omitted_pages,
    })
}

fn ensure_free_name(
    themes: &[Stored],
    name: &ThemeName,
    except: Option<Uuid>,
) -> Result<(), IamError> {
    let wanted = name.as_str().to_lowercase();
    let taken = themes
        .iter()
        .filter(|theme| Some(theme.id) != except)
        .any(|theme| theme.name.to_lowercase() == wanted);

    if taken {
        return Err(IamError::rejected(format!(
            "A theme named \"{}\" already exists.",
            name.as_str()
        )));
    }

    Ok(())
}

fn created_id(body: &Value) -> Result<Uuid, IamError> {
    node(body)["id"]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(malformed)
}

async fn create<C: Caller>(
    caller: &C,
    realm: &str,
    name: &ThemeName,
    tokens: Option<&ThemeTokens>,
    copy_of: Option<Uuid>,
) -> Result<Uuid, IamError> {
    let themes = all_themes(caller, realm).await?;
    ensure_free_name(&themes, name, None)?;
    if themes.len() >= MAX_THEMES {
        return Err(IamError::rejected(format!(
            "A realm holds at most {MAX_THEMES} themes."
        )));
    }
    let source = match copy_of {
        Some(source) => Some(read_theme(caller, realm, source).await?),
        None => None,
    };

    let mut body = Map::new();
    body.insert("name".to_string(), json!(name.as_str()));
    if let Some(tokens) = tokens {
        body.insert("config".to_string(), tokens.as_value().clone());
    } else if let Some(source) = &source {
        body.insert("config".to_string(), source.config.clone());
    }
    if let Some(source) = source
        .as_ref()
        .filter(|source| source.layout_id.is_string())
    {
        body.insert("layout_id".to_string(), source.layout_id.clone());
    }
    let created = send(
        caller,
        ApiRequest::new(Method::POST, format!("{}/themes", portal_path(realm)?))
            .body(Value::Object(body)),
    )
    .await?;
    let id = created_id(&created)?;

    if let Some(source) = &source {
        for page_type in PortalPageType::ALL {
            if let Some(tree) = source.tree(page_type) {
                put_page(caller, realm, id, page_type, &tree).await?;
            }
        }
    }

    Ok(id)
}

fn merge_tokens(stored: &Value, patch: Option<&ThemeTokens>, remove_dark_palette: bool) -> Value {
    let mut config = stored.as_object().cloned().unwrap_or_default();

    for section in SECTIONS {
        let Some(sent) = patch.and_then(|patch| patch.as_value()[section].as_object()) else {
            continue;
        };
        match config.get_mut(section).and_then(Value::as_object_mut) {
            Some(kept) => {
                for (key, value) in sent {
                    kept.insert(key.clone(), value.clone());
                }
            }
            None => {
                config.insert(section.to_string(), Value::Object(sent.clone()));
            }
        }
    }
    if remove_dark_palette {
        config.remove("darkColors");
    }

    Value::Object(config)
}

async fn update<C: Caller>(
    caller: &C,
    realm: &str,
    theme_id: Uuid,
    name: Option<&ThemeName>,
    tokens: Option<&ThemeTokens>,
    remove_dark_palette: bool,
) -> Result<Uuid, IamError> {
    let current = read_theme(caller, realm, theme_id).await?;
    if let Some(name) = name {
        let themes = all_themes(caller, realm).await?;
        ensure_free_name(&themes, name, Some(theme_id))?;
    }

    send_to_theme(
        caller,
        ApiRequest::new(Method::PUT, theme_path(realm, theme_id)?).body(json!({
            "name": name.map_or(current.name.as_str(), ThemeName::as_str),
            "layout_id": current.layout_id,
            "config": merge_tokens(&current.config, tokens, remove_dark_palette),
        })),
    )
    .await?;

    Ok(theme_id)
}

async fn delete<C: Caller>(caller: &C, realm: &str, theme_id: Uuid) -> Result<Uuid, IamError> {
    caller
        .call(&ApiRequest::new(
            Method::DELETE,
            theme_path(realm, theme_id)?,
        ))
        .await
        .map_err(|error| match error {
            ApiFailure::Rejected { status: 400, .. } => IamError::rejected(LIVE_THEME_KEPT),
            other => theme_failure(other),
        })?;

    Ok(theme_id)
}

#[derive(Deserialize)]
struct MissingBlocks {
    page_type: String,
    missing: Vec<String>,
}

fn missing_blocks(message: &str) -> Option<String> {
    let pages = message
        .split("; ")
        .filter_map(|piece| {
            let start = piece.find('{')?;
            serde_json::from_str::<MissingBlocks>(&piece[start..]).ok()
        })
        .map(|page| {
            format!(
                "the {} page misses {}",
                page.page_type,
                page.missing.join(", ")
            )
        })
        .collect::<Vec<_>>();

    (!pages.is_empty()).then(|| format!("The theme cannot go live: {}.", pages.join("; ")))
}

fn activation_failure(error: ApiFailure) -> IamError {
    match error {
        ApiFailure::Rejected {
            status: 422,
            message,
        } => IamError::rejected(missing_blocks(&message).unwrap_or(message)),
        other => theme_failure(other),
    }
}

async fn activate<C: Caller>(
    caller: &C,
    realm: &str,
    theme_id: Uuid,
    fill: &[(PortalPageType, PageTree)],
) -> Result<Uuid, IamError> {
    let current = read_theme(caller, realm, theme_id).await?;

    for page_type in PortalPageType::ALL {
        let Some((_, tree)) = fill.iter().find(|(filled, _)| *filled == page_type) else {
            continue;
        };
        if current.tree(page_type).is_none() {
            caller
                .call(
                    &ApiRequest::new(
                        Method::PUT,
                        format!(
                            "{}/pages/{}",
                            theme_path(realm, theme_id)?,
                            page_type.as_str()
                        ),
                    )
                    .body(json!({ "tree": tree.as_value() })),
                )
                .await
                .map_err(activation_failure)?;
        }
    }
    caller
        .call(&ApiRequest::new(
            Method::POST,
            format!("{}/activate", theme_path(realm, theme_id)?),
        ))
        .await
        .map_err(activation_failure)?;

    Ok(theme_id)
}

async fn deactivate<C: Caller>(caller: &C, realm: &str) -> Result<(), IamError> {
    caller
        .call(&ApiRequest::new(
            Method::POST,
            format!("{}/themes/deactivate", portal_path(realm)?),
        ))
        .await
        .map(|_| ())
        .map_err(|error| match error {
            ApiFailure::Rejected {
                status: 404 | 405, ..
            } => IamError::rejected(NO_BUILT_IN_ROUTE),
            other => theme_failure(other),
        })
}

fn reference(id: Uuid) -> IamResult {
    IamResult::ThemeRef(ThemeRef {
        id: id.hyphenated().to_string(),
    })
}

pub(super) async fn run<C: Caller>(
    caller: &C,
    realm: &str,
    operation: &IamOperation,
) -> Result<IamResult, IamError> {
    match operation {
        IamOperation::PortalThemesList => list(caller, realm).await.map(IamResult::Themes),
        IamOperation::PortalThemesGet { theme_id } => get(caller, realm, *theme_id)
            .await
            .map(|pack| IamResult::ThemePack(Box::new(pack))),
        IamOperation::PortalThemesCreate {
            name,
            tokens,
            copy_of,
        } => create(caller, realm, name, tokens.as_ref(), *copy_of)
            .await
            .map(reference),
        IamOperation::PortalThemesUpdate {
            theme_id,
            name,
            tokens,
            remove_dark_palette,
        } => update(
            caller,
            realm,
            *theme_id,
            name.as_ref(),
            tokens.as_ref(),
            *remove_dark_palette,
        )
        .await
        .map(reference),
        IamOperation::PortalThemesDelete { theme_id } => {
            delete(caller, realm, *theme_id).await.map(reference)
        }
        IamOperation::PortalThemesActivate { theme_id, fill } => {
            activate(caller, realm, *theme_id, fill)
                .await
                .map(reference)
        }
        IamOperation::PortalThemesDeactivate => deactivate(caller, realm)
            .await
            .map(|()| IamResult::Done(Done {})),
        _ => Err(IamError::rejected("not a portal theme operation")),
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;
    use std::sync::Mutex;

    use super::*;

    fn id(n: u32) -> String {
        format!("00000000-0000-0000-0000-{n:012}")
    }

    fn page_keys() -> [&'static str; 14] {
        PortalPageType::ALL.map(PortalPageType::theme_key)
    }

    fn empty_pages() -> Value {
        Value::Object(
            page_keys()
                .into_iter()
                .map(|key| (key.to_string(), json!([])))
                .collect(),
        )
    }

    fn theme(n: u32, name: &str, config: Value, saved: &[(&str, Value)]) -> Value {
        let mut pages = empty_pages();
        for (key, tree) in saved {
            pages[*key] = tree.clone();
        }
        json!({
            "id": id(n), "name": name, "layout_id": null, "config": config, "pages": pages
        })
    }

    struct State {
        log: Vec<(Method, String)>,
        bodies: Vec<Option<Value>>,
        themes: Vec<Value>,
        active: Option<String>,
        page_size: usize,
        deactivate_status: Option<u16>,
        activation_refusal: Option<ApiFailure>,
        created: u32,
    }

    struct Fake {
        state: Mutex<State>,
    }

    impl Fake {
        fn new(themes: Vec<Value>, active: Option<u32>) -> Self {
            Self {
                state: Mutex::new(State {
                    log: Vec::new(),
                    bodies: Vec::new(),
                    themes,
                    active: active.map(id),
                    page_size: 100,
                    deactivate_status: None,
                    activation_refusal: None,
                    created: 100,
                }),
            }
        }

        fn paged(self, page_size: usize) -> Self {
            self.state.lock().unwrap().page_size = page_size;
            self
        }

        fn without_deactivate_route(self, status: u16) -> Self {
            self.state.lock().unwrap().deactivate_status = Some(status);
            self
        }

        fn refusing_activation(self, failure: ApiFailure) -> Self {
            self.state.lock().unwrap().activation_refusal = Some(failure);
            self
        }

        fn calls(&self) -> Vec<(String, String)> {
            self.state
                .lock()
                .unwrap()
                .log
                .iter()
                .map(|(method, path)| {
                    (
                        method.to_string(),
                        path.trim_start_matches("/realms/acme/portal").to_string(),
                    )
                })
                .collect()
        }

        fn writes(&self) -> Vec<(String, String)> {
            self.calls()
                .into_iter()
                .filter(|(method, _)| method != "GET")
                .collect()
        }

        fn stored(&self, n: u32) -> Value {
            self.state
                .lock()
                .unwrap()
                .themes
                .iter()
                .find(|theme| theme["id"] == id(n))
                .cloned()
                .unwrap()
        }

        fn stored_named(&self, name: &str) -> Value {
            self.state
                .lock()
                .unwrap()
                .themes
                .iter()
                .find(|theme| theme["name"] == name)
                .cloned()
                .unwrap()
        }

        fn body_of(&self, call: usize) -> Value {
            self.state.lock().unwrap().bodies[call].clone().unwrap()
        }

        fn active(&self) -> Option<String> {
            self.state.lock().unwrap().active.clone()
        }

        fn count(&self) -> usize {
            self.state.lock().unwrap().themes.len()
        }
    }

    fn not_found() -> ApiFailure {
        ApiFailure::Rejected {
            status: 404,
            message: "FerrisKey answered 404: not found".to_string(),
        }
    }

    impl Caller for Fake {
        async fn call(&self, request: &ApiRequest) -> Result<Value, ApiFailure> {
            let mut state = self.state.lock().unwrap();
            state
                .log
                .push((request.method.clone(), request.path.clone()));
            state.bodies.push(request.body.clone());
            let path = request
                .path
                .trim_start_matches("/realms/acme/portal")
                .to_string();
            let parts = path.trim_matches('/').split('/').collect::<Vec<_>>();
            let position = |state: &State, theme_id: &str| {
                state
                    .themes
                    .iter()
                    .position(|theme| theme["id"] == theme_id)
            };

            match (&request.method, parts.as_slice()) {
                (&Method::GET, ["themes"]) => {
                    let query = |key: &str| {
                        request
                            .query
                            .iter()
                            .find(|(name, _)| *name == key)
                            .and_then(|(_, value)| value.parse::<usize>().ok())
                    };
                    let page = query("page").unwrap();
                    assert_eq!(query("limit"), Some(100));
                    let start = (page - 1) * state.page_size;
                    let data = state
                        .themes
                        .iter()
                        .skip(start)
                        .take(state.page_size)
                        .cloned()
                        .collect::<Vec<_>>();
                    let next = (start + state.page_size < state.themes.len()).then_some(page + 1);
                    Ok(json!({ "data": data, "metadata": { "next_page": next } }))
                }
                (&Method::GET, ["active"]) => {
                    assert_eq!(request.query, [("page_type", "login".to_string())]);
                    Ok(json!({ "theme_id": state.active, "page_tree": [] }))
                }
                (&Method::GET, ["themes", theme_id]) => position(&state, theme_id)
                    .map(|at| json!({ "data": state.themes[at] }))
                    .ok_or_else(not_found),
                (&Method::POST, ["themes"]) => {
                    state.created += 1;
                    let body = request.body.clone().unwrap();
                    let mut created = theme(
                        state.created,
                        body["name"].as_str().unwrap(),
                        body.get("config").cloned().unwrap_or_else(|| json!({})),
                        &[],
                    );
                    created["layout_id"] = body.get("layout_id").cloned().unwrap_or(Value::Null);
                    state.themes.push(created.clone());
                    Ok(json!({ "data": created }))
                }
                (&Method::POST, ["themes", "deactivate"]) => match state.deactivate_status {
                    Some(status) => Err(ApiFailure::Rejected {
                        status,
                        message: "FerrisKey answered an error".to_string(),
                    }),
                    None => {
                        state.active = None;
                        Ok(json!({}))
                    }
                },
                (&Method::PUT, ["themes", theme_id]) => {
                    let at = position(&state, theme_id).ok_or_else(not_found)?;
                    let body = request.body.clone().unwrap();
                    state.themes[at]["name"] = body["name"].clone();
                    state.themes[at]["layout_id"] = body["layout_id"].clone();
                    state.themes[at]["config"] = body["config"].clone();
                    Ok(json!({ "data": state.themes[at] }))
                }
                (&Method::PUT, ["themes", theme_id, "pages", page_type]) => {
                    let at = position(&state, theme_id).ok_or_else(not_found)?;
                    let key = PortalPageType::parse(page_type).unwrap().theme_key();
                    let body = request.body.clone().unwrap();
                    state.themes[at]["pages"][key] = body["tree"].clone();
                    Ok(json!({ "data": state.themes[at] }))
                }
                (&Method::POST, ["themes", theme_id, "activate"]) => {
                    let at = position(&state, theme_id).ok_or_else(not_found)?;
                    if let Some(refusal) = state.activation_refusal.clone() {
                        return Err(refusal);
                    }
                    state.active = Some(state.themes[at]["id"].as_str().unwrap().to_string());
                    Ok(json!({ "message": "Portal theme activated successfully" }))
                }
                (&Method::DELETE, ["themes", theme_id]) => {
                    let at = position(&state, theme_id).ok_or_else(not_found)?;
                    if state.active.as_deref() == Some(theme_id) {
                        return Err(ApiFailure::Rejected {
                            status: 400,
                            message: "FerrisKey answered 400: Portal theme is currently active and cannot be deleted".to_string(),
                        });
                    }
                    state.themes.remove(at);
                    Ok(json!({ "message": "Portal theme deleted successfully" }))
                }
                _ => Err(not_found()),
            }
        }
    }

    fn op(body: Value) -> IamOperation {
        IamOperation::from_str(body.to_string().as_str()).unwrap()
    }

    fn out(result: &IamResult) -> Value {
        serde_json::from_slice(&result.to_json().unwrap()).unwrap()
    }

    fn pair(method: &str, path: &str) -> (String, String) {
        (method.to_string(), path.to_string())
    }

    async fn ask(fake: &Fake, body: Value) -> Result<Value, IamError> {
        run(fake, "acme", &op(body))
            .await
            .map(|result| out(&result))
    }

    fn login_tree() -> Value {
        json!([{ "type": "box", "children": [{ "type": "submit_button" }] }])
    }

    #[tokio::test]
    async fn spec_themes_1_listing_themes_marks_the_live_one_and_names_the_active_id() {
        let config = json!({ "colors": { "primaryButton": "#111111" }, "extra": { "k": 1 } });
        let fake = Fake::new(
            vec![
                theme(
                    1,
                    "Noel",
                    config.clone(),
                    &[("login", login_tree()), ("forgotPassword", login_tree())],
                ),
                theme(2, "Paques", json!({}), &[]),
            ],
            Some(1),
        );

        let answer = ask(&fake, json!({ "type": "portal_themes.list" }))
            .await
            .unwrap();

        assert_eq!(
            answer,
            json!({
                "active_theme_id": id(1),
                "items": [
                    {
                        "id": id(1), "name": "Noel", "tokens": config, "live": true,
                        "customised_pages": ["login", "forgot_password"]
                    },
                    {
                        "id": id(2), "name": "Paques", "tokens": {}, "live": false,
                        "customised_pages": []
                    }
                ]
            })
        );
        assert_eq!(
            fake.calls(),
            [pair("GET", "/themes"), pair("GET", "/active")]
        );
    }

    #[tokio::test]
    async fn spec_themes_21_a_whole_theme_comes_back_in_one_request() {
        let config = json!({ "colors": { "primaryButton": "#111111" } });
        let register_tree = json!([{ "type": "box", "children": [] }]);
        let fake = Fake::new(
            vec![
                theme(
                    1,
                    "Noel",
                    config.clone(),
                    &[("register", register_tree.clone()), ("login", login_tree())],
                ),
                theme(2, "Paques", json!({}), &[]),
            ],
            Some(1),
        );

        let answer = ask(
            &fake,
            json!({ "type": "portal_themes.get", "theme_id": id(1) }),
        )
        .await
        .unwrap();

        assert_eq!(
            answer,
            json!({
                "id": id(1), "name": "Noel", "tokens": config, "live": true,
                "customised_pages": ["login", "register"],
                "pages": { "login": login_tree(), "register": register_tree },
                "omitted_pages": []
            })
        );
        assert_eq!(
            fake.calls(),
            [
                pair("GET", &format!("/themes/{}", id(1))),
                pair("GET", "/active")
            ]
        );
    }

    #[tokio::test]
    async fn spec_themes_21_a_theme_that_is_not_the_active_one_is_not_live() {
        let fake = Fake::new(
            vec![
                theme(1, "Noel", json!({}), &[("login", login_tree())]),
                theme(2, "Paques", json!({}), &[]),
            ],
            Some(2),
        );

        let answer = ask(
            &fake,
            json!({ "type": "portal_themes.get", "theme_id": id(1) }),
        )
        .await
        .unwrap();

        assert_eq!(answer["live"], false);
        assert_eq!(
            ask(
                &fake,
                json!({ "type": "portal_themes.get", "theme_id": id(2) })
            )
            .await
            .unwrap()["live"],
            true
        );

        let none = Fake::new(vec![theme(1, "Noel", json!({}), &[])], None);
        let answer = ask(
            &none,
            json!({ "type": "portal_themes.get", "theme_id": id(1) }),
        )
        .await
        .unwrap();
        assert_eq!(answer["live"], false);
    }

    #[tokio::test]
    async fn spec_themes_21_a_theme_with_no_saved_page_has_empty_pages() {
        let fake = Fake::new(vec![theme(1, "Noel", json!({}), &[])], None);

        let answer = ask(
            &fake,
            json!({ "type": "portal_themes.get", "theme_id": id(1) }),
        )
        .await
        .unwrap();

        assert_eq!(
            answer,
            json!({
                "id": id(1), "name": "Noel", "tokens": {}, "live": false,
                "customised_pages": [], "pages": {}, "omitted_pages": []
            })
        );
    }

    fn heavy_tree(bytes: usize) -> Value {
        let tree = json!([{ "type": "text", "text": "a".repeat(bytes) }]);
        assert!(serde_json::to_vec(&tree).unwrap().len() > bytes);
        tree
    }

    #[tokio::test]
    async fn spec_themes_22_pages_over_the_budget_are_omitted_in_page_type_order() {
        let small = json!([{ "type": "box" }]);
        let fake = Fake::new(
            vec![theme(
                1,
                "Noel",
                json!({}),
                &[
                    ("login", heavy_tree(150_000)),
                    ("register", heavy_tree(150_000)),
                    ("totp", heavy_tree(150_000)),
                    ("forgotPassword", small.clone()),
                    ("consent", heavy_tree(10)),
                ],
            )],
            None,
        );

        let answer = ask(
            &fake,
            json!({ "type": "portal_themes.get", "theme_id": id(1) }),
        )
        .await
        .unwrap();

        let kept = answer["pages"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(kept, ["login", "register"]);
        assert_eq!(
            answer["omitted_pages"],
            json!(["totp", "forgot_password", "consent"])
        );
        assert_eq!(
            answer["customised_pages"],
            json!(["login", "register", "totp", "forgot_password", "consent"])
        );
    }

    #[tokio::test]
    async fn spec_themes_22_the_budget_is_inclusive_and_a_later_small_page_never_skips_ahead() {
        let fits = |bytes: usize| {
            let tree = json!([{ "type": "text", "text": "a".repeat(bytes) }]);
            let size = serde_json::to_vec(&tree).unwrap().len();
            (tree, size)
        };
        let (first, first_size) = fits(200_000);
        let (second, second_size) = fits(1);
        let filler = MAX_PACK_PAGES_BYTES - first_size - second_size;
        let (_, overhead) = fits(0);
        let (third, third_size) = fits(filler - overhead);
        assert_eq!(first_size + second_size + third_size, MAX_PACK_PAGES_BYTES);
        let fake = Fake::new(
            vec![theme(
                1,
                "Noel",
                json!({}),
                &[
                    ("login", first),
                    ("register", second),
                    ("totp", third),
                    ("forgotPassword", json!([{ "type": "box" }])),
                ],
            )],
            None,
        );

        let answer = ask(
            &fake,
            json!({ "type": "portal_themes.get", "theme_id": id(1) }),
        )
        .await
        .unwrap();

        assert_eq!(
            answer["pages"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
            ["login", "register", "totp"]
        );
        assert_eq!(answer["omitted_pages"], json!(["forgot_password"]));
    }

    #[tokio::test]
    async fn spec_themes_21_an_unknown_theme_is_rejected_as_not_found() {
        let fake = Fake::new(Vec::new(), None);

        let error = ask(
            &fake,
            json!({ "type": "portal_themes.get", "theme_id": id(9) }),
        )
        .await
        .unwrap_err();

        assert_eq!(error, IamError::rejected("The theme was not found."));
        assert_eq!(fake.calls(), [pair("GET", &format!("/themes/{}", id(9)))]);
    }

    #[tokio::test]
    async fn spec_themes_1_listing_reads_every_page_of_themes() {
        let themes = (1..=5)
            .map(|n| theme(n, &format!("T{n}"), json!({}), &[]))
            .collect();
        let fake = Fake::new(themes, None).paged(2);

        let answer = ask(&fake, json!({ "type": "portal_themes.list" }))
            .await
            .unwrap();

        assert_eq!(answer["items"].as_array().unwrap().len(), 5);
        assert_eq!(
            fake.calls(),
            [
                pair("GET", "/themes"),
                pair("GET", "/themes"),
                pair("GET", "/themes"),
                pair("GET", "/active")
            ]
        );
    }

    #[tokio::test]
    async fn spec_themes_2_with_no_active_theme_the_id_is_null_and_nothing_is_live() {
        let fake = Fake::new(vec![theme(1, "Noel", json!({}), &[])], None);

        let answer = ask(&fake, json!({ "type": "portal_themes.list" }))
            .await
            .unwrap();

        assert_eq!(answer["active_theme_id"], Value::Null);
        assert_eq!(answer["items"][0]["live"], false);
    }

    #[tokio::test]
    async fn spec_themes_3_a_copy_has_the_tokens_the_layout_and_the_saved_pages_of_its_source() {
        let config =
            json!({ "colors": { "primaryButton": "#111111" }, "fonts": { "baseSize": 16 } });
        let mut noel = theme(1, "Noel", config.clone(), &[("login", login_tree())]);
        noel["layout_id"] = json!(id(77));
        let fake = Fake::new(
            vec![noel.clone(), theme(2, "Autre", json!({}), &[])],
            Some(2),
        );

        let answer = ask(
            &fake,
            json!({ "type": "portal_themes.create", "name": "Paques", "copy_of": id(1) }),
        )
        .await
        .unwrap();

        let paques = fake.stored_named("Paques");
        assert_eq!(answer, json!({ "id": paques["id"] }));
        assert_eq!(paques["config"], config);
        assert_eq!(paques["layout_id"], id(77));
        assert_eq!(paques["pages"]["login"], login_tree());
        assert_eq!(fake.stored(1), noel);
        assert_eq!(
            fake.writes(),
            [
                pair("POST", "/themes"),
                pair(
                    "PUT",
                    &format!("/themes/{}/pages/login", paques["id"].as_str().unwrap())
                )
            ]
        );
        assert_eq!(fake.active(), Some(id(2)));
    }

    #[tokio::test]
    async fn spec_themes_3_given_tokens_replace_the_copied_ones() {
        let fake = Fake::new(
            vec![theme(
                1,
                "Noel",
                json!({ "colors": { "links": "#111111" } }),
                &[],
            )],
            None,
        );
        let tokens = json!({ "colors": { "links": "#222222" } });

        ask(
            &fake,
            json!({
                "type": "portal_themes.create", "name": "Paques", "copy_of": id(1),
                "tokens": tokens
            }),
        )
        .await
        .unwrap();

        assert_eq!(fake.stored_named("Paques")["config"], tokens);
    }

    #[tokio::test]
    async fn spec_themes_3_a_plain_create_sends_the_name_and_the_given_tokens_only() {
        let fake = Fake::new(Vec::new(), None);

        ask(
            &fake,
            json!({ "type": "portal_themes.create", "name": " Noel " }),
        )
        .await
        .unwrap();

        assert_eq!(fake.body_of(1), json!({ "name": "Noel" }));
        assert_eq!(fake.writes(), [pair("POST", "/themes")]);
    }

    #[tokio::test]
    async fn spec_themes_3_a_copy_of_an_unknown_theme_is_not_found_and_creates_nothing() {
        let fake = Fake::new(Vec::new(), None);

        let error = ask(
            &fake,
            json!({ "type": "portal_themes.create", "name": "Paques", "copy_of": id(9) }),
        )
        .await
        .unwrap_err();

        assert_eq!(error, IamError::rejected("The theme was not found."));
        assert!(fake.writes().is_empty());
    }

    #[tokio::test]
    async fn spec_themes_4_a_name_already_taken_ignoring_case_creates_nothing() {
        let fake = Fake::new(vec![theme(1, "Noel", json!({}), &[])], None);

        let error = ask(
            &fake,
            json!({ "type": "portal_themes.create", "name": "noel" }),
        )
        .await
        .unwrap_err();

        assert!(matches!(error, IamError::Rejected { .. }));
        assert!(error.message().contains("already exists"), "{error:?}");
        assert!(fake.writes().is_empty());
    }

    #[tokio::test]
    async fn spec_themes_4_an_empty_or_overlong_name_never_reaches_ferriskey() {
        for name in ["", "   ", &"a".repeat(81)] {
            let body = json!({ "type": "portal_themes.create", "name": name });

            assert!(
                matches!(
                    IamOperation::from_str(body.to_string().as_str()),
                    Err(IamError::Rejected { .. })
                ),
                "{name}"
            );
        }
    }

    #[tokio::test]
    async fn spec_themes_5_the_eleventh_theme_is_rejected_and_nothing_is_created() {
        let themes = (1..=10)
            .map(|n| theme(n, &format!("T{n}"), json!({}), &[]))
            .collect();
        let fake = Fake::new(themes, None);

        let error = ask(
            &fake,
            json!({ "type": "portal_themes.create", "name": "Onze" }),
        )
        .await
        .unwrap_err();

        assert_eq!(
            error,
            IamError::rejected("A realm holds at most 10 themes.")
        );
        assert!(fake.writes().is_empty());
        assert_eq!(fake.count(), 10);
    }

    #[tokio::test]
    async fn spec_themes_6_saving_part_of_the_appearance_keeps_the_other_keys() {
        let stored = json!({
            "colors": { "error": "#AA0000", "primaryButton": "#111111", "vendorColour": "#010101" },
            "darkColors": { "error": "#BB0000" },
            "fonts": { "baseSize": 16 },
            "vendorSection": { "k": 1 }
        });
        let fake = Fake::new(vec![theme(1, "Noel", stored, &[])], None);

        let answer = ask(
            &fake,
            json!({
                "type": "portal_themes.update", "theme_id": id(1),
                "tokens": {
                    "colors": { "primaryButton": "#222222" },
                    "borders": { "buttonRadius": 4 }
                }
            }),
        )
        .await
        .unwrap();

        assert_eq!(answer, json!({ "id": id(1) }));
        assert_eq!(
            fake.stored(1)["config"],
            json!({
                "colors": {
                    "error": "#AA0000", "primaryButton": "#222222", "vendorColour": "#010101"
                },
                "darkColors": { "error": "#BB0000" },
                "fonts": { "baseSize": 16 },
                "borders": { "buttonRadius": 4 },
                "vendorSection": { "k": 1 }
            })
        );
        assert_eq!(
            fake.calls(),
            [
                pair("GET", &format!("/themes/{}", id(1))),
                pair("PUT", &format!("/themes/{}", id(1)))
            ]
        );
    }

    #[tokio::test]
    async fn spec_themes_6_an_update_keeps_the_name_and_the_layout_it_was_not_asked_to_change() {
        let mut noel = theme(1, "Noel", json!({}), &[]);
        noel["layout_id"] = json!(id(77));
        let fake = Fake::new(vec![noel], None);

        ask(
            &fake,
            json!({
                "type": "portal_themes.update", "theme_id": id(1),
                "tokens": { "spacing": { "fieldGap": 8 } }
            }),
        )
        .await
        .unwrap();

        let stored = fake.stored(1);
        assert_eq!(stored["name"], "Noel");
        assert_eq!(stored["layout_id"], id(77));
        assert_eq!(stored["config"], json!({ "spacing": { "fieldGap": 8 } }));
    }

    #[tokio::test]
    async fn spec_themes_6_a_rename_checks_the_other_themes_and_may_change_only_the_case() {
        let fake = Fake::new(
            vec![
                theme(1, "Noel", json!({}), &[]),
                theme(2, "Paques", json!({}), &[]),
            ],
            None,
        );

        let taken = ask(
            &fake,
            json!({ "type": "portal_themes.update", "theme_id": id(1), "name": "PAQUES" }),
        )
        .await
        .unwrap_err();
        assert!(taken.message().contains("already exists"), "{taken:?}");
        assert!(fake.writes().is_empty());

        ask(
            &fake,
            json!({ "type": "portal_themes.update", "theme_id": id(1), "name": "NOEL" }),
        )
        .await
        .unwrap();
        assert_eq!(fake.stored(1)["name"], "NOEL");
    }

    #[tokio::test]
    async fn spec_themes_7_removing_the_dark_palette_drops_dark_colors_only() {
        let fake = Fake::new(
            vec![theme(
                1,
                "Noel",
                json!({ "colors": { "links": "#111111" }, "darkColors": { "links": "#eeeeee" } }),
                &[],
            )],
            None,
        );

        ask(
            &fake,
            json!({
                "type": "portal_themes.update", "theme_id": id(1), "remove_dark_palette": true
            }),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.stored(1)["config"],
            json!({ "colors": { "links": "#111111" } })
        );
    }

    #[tokio::test]
    async fn spec_themes_7_removing_and_setting_the_dark_palette_is_refused_before_any_call() {
        let body = json!({
            "type": "portal_themes.update", "theme_id": id(1),
            "tokens": { "darkColors": { "links": "#000000" } }, "remove_dark_palette": true
        });

        assert!(matches!(
            IamOperation::from_str(body.to_string().as_str()),
            Err(IamError::Rejected { .. })
        ));
    }

    #[tokio::test]
    async fn spec_themes_8_activation_stores_the_empty_pages_before_it_activates() {
        let saved = json!([{ "type": "saved_login" }]);
        let fake = Fake::new(
            vec![theme(1, "Noel", json!({}), &[("login", saved.clone())])],
            None,
        );
        let fill = Value::Object(
            PortalPageType::ALL
                .into_iter()
                .map(|page| (page.as_str().to_string(), login_tree()))
                .collect(),
        );

        let answer = ask(
            &fake,
            json!({ "type": "portal_themes.activate", "theme_id": id(1), "fill": fill }),
        )
        .await
        .unwrap();

        assert_eq!(answer, json!({ "id": id(1) }));
        let writes = fake.writes();
        assert_eq!(writes.len(), 14);
        assert_eq!(
            writes[13],
            pair("POST", &format!("/themes/{}/activate", id(1)))
        );
        assert!(
            writes[..13]
                .iter()
                .all(|(method, path)| method == "PUT" && path.contains("/pages/"))
        );
        assert!(
            !writes
                .iter()
                .any(|write| write == &pair("PUT", &format!("/themes/{}/pages/login", id(1))))
        );
        let stored = fake.stored(1);
        assert_eq!(stored["pages"]["login"], saved);
        for page in PortalPageType::ALL.into_iter().skip(1) {
            assert_eq!(stored["pages"][page.theme_key()], login_tree());
        }
        assert_eq!(fake.active(), Some(id(1)));
        assert_eq!(fake.calls()[0], pair("GET", &format!("/themes/{}", id(1))));
    }

    #[tokio::test]
    async fn spec_themes_8_a_page_outside_fill_is_left_empty() {
        let fake = Fake::new(vec![theme(1, "Noel", json!({}), &[])], None);

        ask(
            &fake,
            json!({
                "type": "portal_themes.activate", "theme_id": id(1),
                "fill": { "register": login_tree() }
            }),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.writes(),
            [
                pair("PUT", &format!("/themes/{}/pages/register", id(1))),
                pair("POST", &format!("/themes/{}/activate", id(1)))
            ]
        );
    }

    #[tokio::test]
    async fn spec_themes_8_activation_without_fill_only_activates() {
        let fake = Fake::new(vec![theme(1, "Noel", json!({}), &[])], None);

        ask(
            &fake,
            json!({ "type": "portal_themes.activate", "theme_id": id(1) }),
        )
        .await
        .unwrap();

        assert_eq!(
            fake.writes(),
            [pair("POST", &format!("/themes/{}/activate", id(1)))]
        );
    }

    #[tokio::test]
    async fn spec_themes_9_a_refused_activation_names_each_page_and_its_missing_blocks() {
        let fake = Fake::new(vec![theme(1, "Noel", json!({}), &[])], None).refusing_activation(
            ApiFailure::Rejected {
                status: 422,
                message: "FerrisKey answered 422: {\"page_type\":\"register\",\"missing\":[\"email_input\",\"submit_button\"]}; {\"page_type\":\"login\",\"missing\":[\"identity_providers\"]}".to_string(),
            },
        );

        let error = ask(
            &fake,
            json!({ "type": "portal_themes.activate", "theme_id": id(1) }),
        )
        .await
        .unwrap_err();

        assert_eq!(
            error,
            IamError::rejected(
                "The theme cannot go live: the register page misses email_input, submit_button; the login page misses identity_providers."
            )
        );
        assert_eq!(fake.active(), None);
    }

    #[tokio::test]
    async fn spec_themes_9_a_refusal_that_names_no_block_keeps_its_own_message() {
        let fake = Fake::new(vec![theme(1, "Noel", json!({}), &[])], None).refusing_activation(
            ApiFailure::Rejected {
                status: 422,
                message: "FerrisKey answered 422: something else".to_string(),
            },
        );

        let error = ask(
            &fake,
            json!({ "type": "portal_themes.activate", "theme_id": id(1) }),
        )
        .await
        .unwrap_err();

        assert_eq!(
            error,
            IamError::rejected("FerrisKey answered 422: something else")
        );
    }

    #[tokio::test]
    async fn spec_themes_10_going_back_to_the_default_posts_to_the_deactivate_route() {
        let fake = Fake::new(vec![theme(1, "Noel", json!({}), &[])], Some(1));

        let answer = ask(&fake, json!({ "type": "portal_themes.deactivate" }))
            .await
            .unwrap();

        assert_eq!(answer, json!({}));
        assert_eq!(fake.calls(), [pair("POST", "/themes/deactivate")]);
        assert_eq!(fake.active(), None);
    }

    #[tokio::test]
    async fn spec_themes_11_a_ferriskey_without_the_route_is_a_rejection() {
        for status in [404, 405] {
            let fake = Fake::new(Vec::new(), None).without_deactivate_route(status);

            let error = ask(&fake, json!({ "type": "portal_themes.deactivate" }))
                .await
                .unwrap_err();

            assert_eq!(
                error,
                IamError::rejected("This FerrisKey version cannot go back to its built-in pages.")
            );
        }
    }

    #[tokio::test]
    async fn another_failure_of_the_deactivate_route_keeps_its_meaning() {
        let refused = Fake::new(Vec::new(), None).without_deactivate_route(403);

        let error = ask(&refused, json!({ "type": "portal_themes.deactivate" }))
            .await
            .unwrap_err();

        assert_eq!(error, IamError::rejected("FerrisKey answered an error"));
    }

    #[tokio::test]
    async fn spec_themes_12_deleting_the_live_theme_is_a_rejection_and_keeps_it() {
        let fake = Fake::new(vec![theme(1, "Noel", json!({}), &[])], Some(1));

        let error = ask(
            &fake,
            json!({ "type": "portal_themes.delete", "theme_id": id(1) }),
        )
        .await
        .unwrap_err();

        assert_eq!(
            error,
            IamError::rejected("The live theme cannot be deleted.")
        );
        assert_eq!(fake.count(), 1);
    }

    #[tokio::test]
    async fn spec_themes_12_deleting_another_theme_removes_only_that_one() {
        let fake = Fake::new(
            vec![
                theme(1, "Noel", json!({}), &[]),
                theme(2, "Paques", json!({}), &[]),
            ],
            Some(1),
        );

        let answer = ask(
            &fake,
            json!({ "type": "portal_themes.delete", "theme_id": id(2) }),
        )
        .await
        .unwrap();

        assert_eq!(answer, json!({ "id": id(2) }));
        assert_eq!(
            fake.calls(),
            [pair("DELETE", &format!("/themes/{}", id(2)))]
        );
        assert_eq!(fake.count(), 1);
    }

    #[tokio::test]
    async fn an_unknown_theme_is_rejected_on_every_theme_route() {
        let bodies = [
            json!({ "type": "portal_themes.update", "theme_id": id(9), "name": "N" }),
            json!({ "type": "portal_themes.delete", "theme_id": id(9) }),
            json!({ "type": "portal_themes.activate", "theme_id": id(9) }),
        ];

        for body in bodies {
            let fake = Fake::new(vec![theme(1, "Noel", json!({}), &[])], None);

            let error = ask(&fake, body.clone()).await.unwrap_err();

            assert_eq!(
                error,
                IamError::rejected("The theme was not found."),
                "{body}"
            );
            assert!(fake.writes().iter().all(|(method, _)| method == "DELETE"));
        }
    }

    #[tokio::test]
    async fn spec_themes_1_a_realm_that_is_not_a_segment_makes_no_call() {
        let fake = Fake::new(Vec::new(), None);

        let error = run(&fake, "a/b", &op(json!({ "type": "portal_themes.list" })))
            .await
            .unwrap_err();

        assert!(!error.is_retry());
        assert!(fake.calls().is_empty());
    }

    #[tokio::test]
    async fn spec_themes_1_a_down_ferriskey_is_retried_and_a_bad_token_too() {
        struct Down(ApiFailure);

        impl Caller for Down {
            async fn call(&self, _: &ApiRequest) -> Result<Value, ApiFailure> {
                Err(self.0.clone())
            }
        }

        for failure in [
            ApiFailure::Retry("down".to_string()),
            ApiFailure::Unauthorized,
        ] {
            let error = run(
                &Down(failure),
                "acme",
                &op(json!({ "type": "portal_themes.list" })),
            )
            .await
            .unwrap_err();

            assert!(error.is_retry());
        }
    }

    #[tokio::test]
    async fn spec_themes_1_an_answer_in_an_unknown_shape_is_rejected() {
        struct Odd(Value);

        impl Caller for Odd {
            async fn call(&self, _: &ApiRequest) -> Result<Value, ApiFailure> {
                Ok(self.0.clone())
            }
        }

        let error = run(
            &Odd(json!({ "data": [{ "id": "nope" }], "metadata": {} })),
            "acme",
            &op(json!({ "type": "portal_themes.list" })),
        )
        .await
        .unwrap_err();

        assert!(!error.is_retry());
    }

    #[test]
    fn spec_themes_6_the_merge_replaces_a_section_that_was_not_an_object() {
        let IamOperation::PortalThemesCreate {
            tokens: Some(patch),
            ..
        } = op(json!({
            "type": "portal_themes.create", "name": "N",
            "tokens": { "colors": { "links": "#111111" } }
        }))
        else {
            panic!("a create with tokens");
        };

        assert_eq!(
            merge_tokens(&json!({ "colors": null }), Some(&patch), false),
            json!({ "colors": { "links": "#111111" } })
        );
        assert_eq!(
            merge_tokens(&json!(null), Some(&patch), false),
            json!({ "colors": { "links": "#111111" } })
        );
    }
}
