//! What a chat client may offer next to an object it shows.
//!
//! The control plane decides which actions exist for an incident, a signal,
//! a page, a shift or a swap request, given its state. A client renders each
//! one as a button and, on a click, calls `method path`, opening a form first
//! when the action has one. The list depends on the object, never on who
//! looks at it: everybody in a channel sees the same message, and the control
//! plane checks state and rights again on every call.
//!
//! The limits are Discord's, the only client for now: a modal has a title of
//! at most 45 characters and at most five fields, and a field label is at
//! most 45 characters.

use serde::Serialize;
use utoipa::ToSchema;

use crate::CoreError;

pub const TITLE_LIMIT: usize = 45;
pub const LABEL_LIMIT: usize = 45;
pub const FIELD_LIMIT: usize = 5;
pub const OPTION_LIMIT: usize = 25;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActionStyle {
    Primary,
    Secondary,
    Success,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "UPPERCASE")]
pub enum ActionMethod {
    Post,
    Put,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    /// One line of text.
    Short,
    /// Several lines of text.
    Paragraph,
    /// One value among `options`.
    Select,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FieldOption {
    value: String,
    label: String,
}

impl FieldOption {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
        }
    }
}

/// One input of a form. The value typed or chosen is sent under `name`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FormField {
    name: String,
    label: String,
    kind: FieldKind,
    required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_length: Option<u16>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    options: Vec<FieldOption>,
}

impl FormField {
    pub fn short(name: &str, label: &str, max_length: u16) -> Result<Self, CoreError> {
        Self::text(name, label, FieldKind::Short, max_length)
    }

    pub fn paragraph(name: &str, label: &str, max_length: u16) -> Result<Self, CoreError> {
        Self::text(name, label, FieldKind::Paragraph, max_length)
    }

    /// A choice is always required: a select with nothing chosen has no
    /// meaning for any action offered here.
    pub fn select(name: &str, label: &str, options: Vec<FieldOption>) -> Result<Self, CoreError> {
        if options.is_empty() || options.len() > OPTION_LIMIT {
            return Err(invalid(format!(
                "the field '{name}' must offer between 1 and {OPTION_LIMIT} options"
            )));
        }
        Ok(Self {
            options,
            ..Self::base(name, label, FieldKind::Select)?
        })
    }

    pub fn optional(self) -> Self {
        Self {
            required: false,
            ..self
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn kind(&self) -> FieldKind {
        self.kind
    }

    pub fn is_required(&self) -> bool {
        self.required
    }

    fn text(name: &str, label: &str, kind: FieldKind, max_length: u16) -> Result<Self, CoreError> {
        if max_length == 0 {
            return Err(invalid(format!("the field '{name}' must accept some text")));
        }
        Ok(Self {
            max_length: Some(max_length),
            ..Self::base(name, label, kind)?
        })
    }

    fn base(name: &str, label: &str, kind: FieldKind) -> Result<Self, CoreError> {
        if name.is_empty() {
            return Err(invalid("a field needs a name".to_string()));
        }
        within(label, LABEL_LIMIT, "field label")?;
        Ok(Self {
            name: name.to_string(),
            label: label.to_string(),
            kind,
            required: true,
            max_length: None,
            options: Vec::new(),
        })
    }
}

/// What a client asks for before calling the action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ActionForm {
    title: String,
    fields: Vec<FormField>,
}

impl ActionForm {
    pub fn new(title: &str, fields: Vec<FormField>) -> Result<Self, CoreError> {
        within(title, TITLE_LIMIT, "form title")?;
        if fields.is_empty() || fields.len() > FIELD_LIMIT {
            return Err(invalid(format!(
                "a form has between 1 and {FIELD_LIMIT} fields"
            )));
        }
        let mut names: Vec<&str> = fields.iter().map(FormField::name).collect();
        names.sort_unstable();
        if names.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(invalid("two fields of a form share a name".to_string()));
        }
        Ok(Self {
            title: title.to_string(),
            fields,
        })
    }

    pub fn fields(&self) -> &[FormField] {
        &self.fields
    }
}

/// One action a client may offer. `id` names the action
/// (`incident.take`), and stays the same for every object it applies to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OfferedAction {
    id: String,
    label: String,
    style: ActionStyle,
    method: ActionMethod,
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    form: Option<ActionForm>,
}

impl OfferedAction {
    /// `path` is the API path below the API root, starting with `/`.
    pub fn new(
        id: &str,
        label: &str,
        style: ActionStyle,
        method: ActionMethod,
        path: String,
    ) -> Result<Self, CoreError> {
        if id.is_empty() {
            return Err(invalid("an action needs an id".to_string()));
        }
        within(label, LABEL_LIMIT, "action label")?;
        if !path.starts_with('/') {
            return Err(invalid(format!("the path of '{id}' must start with '/'")));
        }
        Ok(Self {
            id: id.to_string(),
            label: label.to_string(),
            style,
            method,
            path,
            form: None,
        })
    }

    pub fn with_form(self, form: ActionForm) -> Self {
        Self {
            form: Some(form),
            ..self
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn method(&self) -> ActionMethod {
        self.method
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn form(&self) -> Option<&ActionForm> {
        self.form.as_ref()
    }
}

fn within(text: &str, limit: usize, what: &str) -> Result<(), CoreError> {
    let length = text.chars().count();
    if length == 0 || length > limit {
        return Err(invalid(format!(
            "a {what} has between 1 and {limit} characters"
        )));
    }
    Ok(())
}

fn invalid(reason: String) -> CoreError {
    CoreError::InternalError(reason)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn resolve() -> OfferedAction {
        OfferedAction::new(
            "incident.resolve",
            "Résoudre",
            ActionStyle::Success,
            ActionMethod::Post,
            "/platform/incidents/0b8f/resolve".to_string(),
        )
        .unwrap()
        .with_form(
            ActionForm::new(
                "Résoudre l'incident",
                vec![FormField::paragraph("summary", "Résumé", 2000).unwrap()],
            )
            .unwrap(),
        )
    }

    #[test]
    fn an_action_serialises_to_the_frozen_shape() {
        assert_eq!(
            serde_json::to_value(resolve()).unwrap(),
            json!({
                "id": "incident.resolve",
                "label": "Résoudre",
                "style": "success",
                "method": "POST",
                "path": "/platform/incidents/0b8f/resolve",
                "form": {
                    "title": "Résoudre l'incident",
                    "fields": [{
                        "name": "summary",
                        "label": "Résumé",
                        "kind": "paragraph",
                        "required": true,
                        "max_length": 2000
                    }]
                }
            })
        );
    }

    #[test]
    fn an_action_without_form_has_no_form_key() {
        let take = OfferedAction::new(
            "incident.take",
            "Je prends",
            ActionStyle::Primary,
            ActionMethod::Post,
            "/platform/incidents/0b8f/take".to_string(),
        )
        .unwrap();

        assert!(serde_json::to_value(take).unwrap().get("form").is_none());
    }

    #[test]
    fn a_select_needs_options() {
        assert!(FormField::select("severity", "Sévérité", vec![]).is_err());
    }

    #[test]
    fn a_modal_holds_at_most_five_fields() {
        let fields = (0..6)
            .map(|n| FormField::short(&format!("f{n}"), "Champ", 10).unwrap())
            .collect();

        assert!(ActionForm::new("Trop", fields).is_err());
    }

    #[test]
    fn two_fields_cannot_share_a_name() {
        let fields = vec![
            FormField::short("note", "Note", 10).unwrap(),
            FormField::short("note", "Autre", 10).unwrap(),
        ];

        assert!(ActionForm::new("Doublon", fields).is_err());
    }

    #[test]
    fn a_label_longer_than_discord_allows_is_refused() {
        let long = "x".repeat(LABEL_LIMIT + 1);

        assert!(
            OfferedAction::new(
                "a",
                &long,
                ActionStyle::Primary,
                ActionMethod::Post,
                "/a".to_string()
            )
            .is_err()
        );
    }

    #[test]
    fn a_path_must_be_absolute() {
        assert!(
            OfferedAction::new(
                "a",
                "A",
                ActionStyle::Primary,
                ActionMethod::Post,
                "platform/a".to_string()
            )
            .is_err()
        );
    }
}
