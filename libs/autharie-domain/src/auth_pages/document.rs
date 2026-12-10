use std::collections::{BTreeMap, HashSet};

use serde::Serialize;
use serde_json::{Map, Value};

use super::{AuthPageError, PageVersion};

pub const MAX_BODY_BYTES: usize = 128 * 1024;
pub const MAX_NODES: usize = 400;
pub const MAX_DEPTH: usize = 12;
pub const MAX_ID_CHARACTERS: usize = 64;
pub const MAX_CONTENT_CHARACTERS: usize = 2000;
pub const MAX_PROPS: usize = 40;
pub const MAX_TEXT_CHARACTERS: usize = 500;
pub const MAX_LIST_ITEMS: usize = 50;
pub const MAX_LIST_ITEM_CHARACTERS: usize = 200;

pub const BLOCK_TYPES: &[&str] = &[
    "container",
    "card",
    "card-header",
    "card-content",
    "card-footer",
    "spacer",
    "divider",
    "heading",
    "text",
    "image",
    "button",
    "username_input",
    "first_name_input",
    "last_name_input",
    "email_input",
    "password_input",
    "password_confirm_input",
    "totp_input",
    "user_code_input",
    "input",
    "submit_button",
    "forgot_password_link",
    "register_link",
    "back_to_login_link",
    "passkey_button",
    "magic_link_button",
    "identity_providers",
    "form_error_banner",
    "consent_scopes",
    "consent_allow_button",
    "consent_deny_button",
    "device_consent",
    "device_approve_button",
    "device_deny_button",
    "account_list",
    "totp_qr_code",
    "totp_secret",
];

pub const PROP_KEYS: &[&str] = &[
    "dir", "gap", "pad", "align", "w", "maxw", "bg", "r", "ta", "level", "fw", "color", "fs",
    "src", "alt", "h", "th", "href", "variant", "full", "ph", "helper", "name", "type", "list",
    "app",
];

const URL_KEYS: [&str; 2] = ["href", "src"];
const NODE_FIELDS: [&str; 5] = ["id", "type", "content", "p", "c"];
const SHOWN_CHARACTERS: usize = 40;

pub(super) fn shown(value: &str) -> String {
    let mut shown: String = value.chars().take(SHOWN_CHARACTERS).collect();
    if value.chars().count() > SHOWN_CHARACTERS {
        shown.push('…');
    }

    shown.escape_debug().to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VerticalAlign {
    Center,
    Top,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum PropValue {
    Text(String),
    Number(serde_json::Number),
    List(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Node {
    id: String,
    #[serde(rename = "type")]
    block: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<String>,
    p: BTreeMap<String, PropValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    c: Option<Vec<Node>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PageDocument {
    va: VerticalAlign,
    tree: Vec<Node>,
}

struct Walk<'v> {
    ids: HashSet<&'v str>,
    nodes: usize,
}

impl PageDocument {
    pub fn parse(value: &Value) -> Result<Self, AuthPageError> {
        let object = value
            .as_object()
            .ok_or_else(|| AuthPageError::invalid("document is not an object"))?;
        unknown_fields(object, &["va", "tree"], "document")?;

        let va = match object.get("va") {
            None => return Err(AuthPageError::invalid("va is required")),
            Some(Value::String(value)) if value == "center" => VerticalAlign::Center,
            Some(Value::String(value)) if value == "top" => VerticalAlign::Top,
            Some(_) => return Err(AuthPageError::invalid("va is not 'center' or 'top'")),
        };

        let tree = match object.get("tree") {
            None => return Err(AuthPageError::invalid("tree is required")),
            Some(Value::Array(items)) => items,
            Some(_) => return Err(AuthPageError::invalid("tree is not an array")),
        };

        let mut walk = Walk {
            ids: HashSet::new(),
            nodes: 0,
        };
        let tree = walk.nodes(tree, "tree", 1)?;

        Ok(Self { va, tree })
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

fn unknown_fields(
    object: &Map<String, Value>,
    allowed: &[&str],
    path: &str,
) -> Result<(), AuthPageError> {
    match object.keys().find(|key| !allowed.contains(&key.as_str())) {
        None => Ok(()),
        Some(key) => Err(AuthPageError::invalid(format!(
            "{path} has an unknown field '{}'",
            shown(key)
        ))),
    }
}

fn counts_characters(text: &str, limit: usize) -> bool {
    text.chars().take(limit + 1).count() <= limit
}

fn is_url_or_path(text: &str) -> bool {
    if text.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }

    if let Some(rest) = text.strip_prefix("https://") {
        return !rest.is_empty() && !rest.starts_with(['/', '\\', '?', '#', '@']);
    }

    text.starts_with('/') && !text.starts_with("//") && !text.starts_with("/\\")
}

impl<'v> Walk<'v> {
    fn nodes(
        &mut self,
        items: &'v [Value],
        path: &str,
        depth: usize,
    ) -> Result<Vec<Node>, AuthPageError> {
        items
            .iter()
            .enumerate()
            .map(|(index, item)| self.node(item, &format!("{path}[{index}]"), depth))
            .collect()
    }

    fn node(&mut self, value: &'v Value, path: &str, depth: usize) -> Result<Node, AuthPageError> {
        if depth > MAX_DEPTH {
            return Err(AuthPageError::invalid(format!(
                "{path} is nested deeper than {MAX_DEPTH} levels"
            )));
        }
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(AuthPageError::invalid(format!(
                "{path} is beyond the {MAX_NODES} nodes a document may hold"
            )));
        }

        let object = value
            .as_object()
            .ok_or_else(|| AuthPageError::invalid(format!("{path} is not an object")))?;
        unknown_fields(object, &NODE_FIELDS, path)?;

        let id = self.id(object.get("id"), path)?;
        let block = block_type(object.get("type"), path)?;
        let content = content(object.get("content"), path)?;
        let p = props(object.get("p"), path)?;
        let c = match object.get("c") {
            None => None,
            Some(Value::Array(items)) => {
                Some(self.nodes(items, &format!("{path}.c"), depth + 1)?)
            }
            Some(_) => {
                return Err(AuthPageError::invalid(format!("{path}.c is not an array")));
            }
        };

        Ok(Node {
            id,
            block,
            content,
            p,
            c,
        })
    }

    fn id(&mut self, value: Option<&'v Value>, path: &str) -> Result<String, AuthPageError> {
        let id = match value {
            None => return Err(AuthPageError::invalid(format!("{path}.id is required"))),
            Some(Value::String(id)) => id.as_str(),
            Some(_) => {
                return Err(AuthPageError::invalid(format!("{path}.id is not a string")));
            }
        };

        let valid = (1..=MAX_ID_CHARACTERS).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if !valid {
            return Err(AuthPageError::invalid(format!(
                "{path}.id is not 1 to {MAX_ID_CHARACTERS} characters of A-Z, a-z, 0-9, _ or -"
            )));
        }
        if !self.ids.insert(id) {
            return Err(AuthPageError::invalid(format!(
                "{path}.id '{id}' is already used in the document"
            )));
        }

        Ok(id.to_string())
    }
}

fn block_type(value: Option<&Value>, path: &str) -> Result<String, AuthPageError> {
    match value {
        None => Err(AuthPageError::invalid(format!("{path}.type is required"))),
        Some(Value::String(block)) if BLOCK_TYPES.contains(&block.as_str()) => Ok(block.clone()),
        Some(Value::String(block)) => Err(AuthPageError::invalid(format!(
            "{path}.type '{}' is not a known block type",
            shown(block)
        ))),
        Some(_) => Err(AuthPageError::invalid(format!(
            "{path}.type is not a string"
        ))),
    }
}

fn content(value: Option<&Value>, path: &str) -> Result<Option<String>, AuthPageError> {
    let text = match value {
        None => return Ok(None),
        Some(Value::String(text)) => text,
        Some(_) => {
            return Err(AuthPageError::invalid(format!(
                "{path}.content is not a string"
            )));
        }
    };

    if !counts_characters(text, MAX_CONTENT_CHARACTERS) {
        return Err(AuthPageError::invalid(format!(
            "{path}.content is longer than {MAX_CONTENT_CHARACTERS} characters"
        )));
    }
    if text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(AuthPageError::invalid(format!(
            "{path}.content holds a control character"
        )));
    }

    Ok(Some(text.clone()))
}

fn props(value: Option<&Value>, path: &str) -> Result<BTreeMap<String, PropValue>, AuthPageError> {
    let object = match value {
        None => return Err(AuthPageError::invalid(format!("{path}.p is required"))),
        Some(Value::Object(object)) => object,
        Some(_) => {
            return Err(AuthPageError::invalid(format!("{path}.p is not an object")));
        }
    };

    if object.len() > MAX_PROPS {
        return Err(AuthPageError::invalid(format!(
            "{path}.p holds more than {MAX_PROPS} props"
        )));
    }

    object
        .iter()
        .map(|(key, value)| {
            if !PROP_KEYS.contains(&key.as_str()) {
                return Err(AuthPageError::invalid(format!(
                    "{path}.p has an unknown prop '{}'",
                    shown(key)
                )));
            }

            Ok((key.clone(), prop(key, value, &format!("{path}.p.{key}"))?))
        })
        .collect()
}

fn prop(key: &str, value: &Value, path: &str) -> Result<PropValue, AuthPageError> {
    match value {
        Value::String(text) => {
            if !counts_characters(text, MAX_TEXT_CHARACTERS) {
                return Err(AuthPageError::invalid(format!(
                    "{path} is longer than {MAX_TEXT_CHARACTERS} characters"
                )));
            }
            if text.chars().any(char::is_control) {
                return Err(AuthPageError::invalid(format!(
                    "{path} holds a control character"
                )));
            }
            if URL_KEYS.contains(&key) && !is_url_or_path(text) {
                return Err(AuthPageError::invalid(format!(
                    "{path} is not an https URL or a path"
                )));
            }

            Ok(PropValue::Text(text.clone()))
        }
        _ if URL_KEYS.contains(&key) => Err(AuthPageError::invalid(format!(
            "{path} is not an https URL or a path"
        ))),
        Value::Number(number) => {
            if number.as_f64().is_some_and(f64::is_finite) {
                Ok(PropValue::Number(number.clone()))
            } else {
                Err(AuthPageError::invalid(format!("{path} is not finite")))
            }
        }
        Value::Array(items) => list(items, path),
        _ => Err(AuthPageError::invalid(format!(
            "{path} is not a string, a number or an array of strings"
        ))),
    }
}

fn list(items: &[Value], path: &str) -> Result<PropValue, AuthPageError> {
    if items.len() > MAX_LIST_ITEMS {
        return Err(AuthPageError::invalid(format!(
            "{path} holds more than {MAX_LIST_ITEMS} items"
        )));
    }

    items
        .iter()
        .enumerate()
        .map(|(index, item)| match item {
            Value::String(text) if text.chars().any(char::is_control) => Err(
                AuthPageError::invalid(format!("{path}[{index}] holds a control character")),
            ),
            Value::String(text) if counts_characters(text, MAX_LIST_ITEM_CHARACTERS) => {
                Ok(text.clone())
            }
            Value::String(_) => Err(AuthPageError::invalid(format!(
                "{path}[{index}] is longer than {MAX_LIST_ITEM_CHARACTERS} characters"
            ))),
            _ => Err(AuthPageError::invalid(format!(
                "{path}[{index}] is not a string"
            ))),
        })
        .collect::<Result<Vec<_>, _>>()
        .map(PropValue::List)
}

#[derive(Debug, Clone, PartialEq)]
pub struct PageSave {
    pub document: PageDocument,
    pub version: Option<PageVersion>,
}

impl PageSave {
    pub fn from_body(bytes: &[u8]) -> Result<Self, AuthPageError> {
        if bytes.len() > MAX_BODY_BYTES {
            return Err(AuthPageError::invalid(format!(
                "the body is larger than {} KiB",
                MAX_BODY_BYTES / 1024
            )));
        }

        let value: Value = serde_json::from_slice(bytes).map_err(|error| {
            AuthPageError::invalid(format!("the body is not valid JSON: {error}"))
        })?;
        let object = value
            .as_object()
            .ok_or_else(|| AuthPageError::invalid("the body is not an object"))?;
        unknown_fields(object, &["document", "version"], "the body")?;

        let document = object
            .get("document")
            .ok_or_else(|| AuthPageError::invalid("document is required"))?;
        let version = match object.get("version") {
            None | Some(Value::Null) => None,
            Some(value) => Some(PageVersion::new(value.as_i64().ok_or_else(|| {
                AuthPageError::invalid("version is not a positive integer")
            })?)?),
        };

        Ok(Self {
            document: PageDocument::parse(document)?,
            version,
        })
    }
}
