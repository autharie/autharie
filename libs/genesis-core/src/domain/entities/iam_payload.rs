use std::collections::BTreeMap;
use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::domain::entities::smtp_payload::is_secret_key;
use crate::domain::error::GenesisError;

const DEFAULT_PAGE: u32 = 1;
const DEFAULT_LIMIT: u32 = 25;
const MAX_NAME: usize = 100;
const MAX_CLIENT_ID: usize = 63;
const MAX_LIST: usize = 10;
const MAX_URI: usize = 2048;
const MAX_LIFETIME: i64 = 2_592_000;
const MAX_ROLE_DESCRIPTION: usize = 500;
const MAX_ORGANISATION_DESCRIPTION: usize = 500;
const MAX_ALIAS: usize = 63;
const MAX_DOMAIN: usize = 253;
const MAX_DOMAIN_LABEL: usize = 63;
const MAX_PERMISSIONS: usize = 100;
const MAX_PERMISSION: usize = 64;
const MAX_TEMPLATE_BODY: usize = 256 * 1024;
const MAX_PAGE_TREE: usize = 128 * 1024;
const MAX_THEME_NAME: usize = 80;
const MAX_THEME_TOKENS: usize = 32 * 1024;
const KEY_TYPE: &str = "RSA";
const KEY_ALGORITHM: &str = "RSA-OAEP-256";

#[derive(Serialize, Deserialize)]
#[serde(tag = "type")]
enum Operation {
    #[serde(rename = "applications.list")]
    List {
        #[serde(default = "first_page")]
        page: u32,
        #[serde(default = "default_limit")]
        limit: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        search: Option<String>,
    },
    #[serde(rename = "applications.get")]
    Get { id: Uuid },
    #[serde(rename = "admin_access.issue")]
    IssueAdminAccess,
    #[serde(rename = "admin_user.issue")]
    IssueAdminUser { email: String },
    #[serde(rename = "realms.create")]
    CreateRealm {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_name: Option<String>,
    },
    #[serde(rename = "users.list")]
    ListUsers {
        #[serde(default = "first_page")]
        page: u32,
        #[serde(default = "default_limit")]
        limit: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        search: Option<String>,
    },
    #[serde(rename = "users.get")]
    GetUser { id: Uuid },
    #[serde(rename = "users.create")]
    CreateUser {
        email: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        firstname: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lastname: Option<String>,
    },
    #[serde(rename = "users.set_enabled")]
    SetUserEnabled { id: Uuid, enabled: bool },
    #[serde(rename = "users.reset_password")]
    ResetUserPassword { id: Uuid },
    #[serde(rename = "users.unlock")]
    UnlockUser { id: Uuid },
    #[serde(rename = "users.revoke_sessions")]
    RevokeUserSessions { id: Uuid },
    #[serde(rename = "users.delete")]
    DeleteUser { id: Uuid },
    #[serde(rename = "applications.create")]
    CreateApplication(CreateApplication),
    #[serde(rename = "applications.update")]
    UpdateApplication(UpdateApplication),
    #[serde(rename = "applications.delete")]
    DeleteApplication(DeleteApplication),
    #[serde(rename = "applications.reveal_secret")]
    RevealApplicationSecret(RevealApplicationSecret),
    #[serde(rename = "roles.list")]
    ListRoles(ListRoles),
    #[serde(rename = "roles.get")]
    GetRole(RoleRef),
    #[serde(rename = "roles.create")]
    CreateRole(CreateRole),
    #[serde(rename = "roles.update")]
    UpdateRole(UpdateRole),
    #[serde(rename = "roles.delete")]
    DeleteRole(RoleRef),
    #[serde(rename = "organisations.list")]
    ListOrganisations(ListOrganisations),
    #[serde(rename = "organisations.get")]
    GetOrganisation(OrganisationRef),
    #[serde(rename = "organisations.create")]
    CreateOrganisation(CreateOrganisation),
    #[serde(rename = "organisations.update")]
    UpdateOrganisation(UpdateOrganisation),
    #[serde(rename = "organisations.delete")]
    DeleteOrganisation(OrganisationRef),
    #[serde(rename = "email_templates.list")]
    ListEmailTemplates(ListEmailTemplates),
    #[serde(rename = "email_templates.get")]
    GetEmailTemplate(TemplateRef),
    #[serde(rename = "email_templates.variables")]
    EmailTemplateVariables(TemplateVariables),
    #[serde(rename = "email_templates.export")]
    ExportEmailTemplate(ExportEmailTemplate),
    #[serde(rename = "email_templates.create")]
    CreateEmailTemplate(CreateEmailTemplate),
    #[serde(rename = "email_templates.rename")]
    RenameEmailTemplate(RenameEmailTemplate),
    #[serde(rename = "email_templates.update")]
    UpdateEmailTemplate(UpdateEmailTemplate),
    #[serde(rename = "email_templates.delete")]
    DeleteEmailTemplate(TemplateRef),
    #[serde(rename = "portal_pages.get")]
    GetPortalPage(PortalPageRef),
    #[serde(rename = "portal_pages.put")]
    PutPortalPage(PutPortalPage),
    #[serde(rename = "portal_themes.list")]
    ListPortalThemes(NoParameters),
    #[serde(rename = "portal_themes.get")]
    GetPortalTheme(PortalThemeRef),
    #[serde(rename = "portal_themes.create")]
    CreatePortalTheme(CreatePortalTheme),
    #[serde(rename = "portal_themes.update")]
    UpdatePortalTheme(UpdatePortalTheme),
    #[serde(rename = "portal_themes.delete")]
    DeletePortalTheme(PortalThemeRef),
    #[serde(rename = "portal_themes.activate")]
    ActivatePortalTheme(ActivatePortalTheme),
    #[serde(rename = "portal_themes.deactivate")]
    DeactivatePortalTheme(NoParameters),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoParameters {}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PortalPageType {
    Login,
    Register,
    Totp,
    ForgotPassword,
    ResetPassword,
    MagicLinkRequest,
    MagicLinkVerify,
    VerifyEmail,
    EmailVerified,
    TotpSetup,
    DeviceVerify,
    DeviceVerified,
    Consent,
    AccountChooser,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PortalPageRef {
    theme_id: Uuid,
    page_type: PortalPageType,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PutPortalPage {
    theme_id: Uuid,
    page_type: PortalPageType,
    tree: Value,
}

impl PutPortalPage {
    fn validate(&self) -> Result<(), GenesisError> {
        check_page_tree(&self.tree)
    }
}

fn check_page_tree(tree: &Value) -> Result<(), GenesisError> {
    let size = serde_json::to_vec(tree).map_err(invalid)?.len();
    if !tree.is_array() || size > MAX_PAGE_TREE {
        return Err(invalid("the page tree is not valid"));
    }
    Ok(())
}

fn check_theme_name(name: &str) -> Result<(), GenesisError> {
    let length = name.chars().count();
    if name.trim() != name || !(1..=MAX_THEME_NAME).contains(&length) || has_control(name) {
        return Err(invalid("the theme name is not valid"));
    }
    Ok(())
}

fn check_theme_tokens(tokens: &Value) -> Result<(), GenesisError> {
    let size = serde_json::to_vec(tokens).map_err(invalid)?.len();
    if !tokens.is_object() || size > MAX_THEME_TOKENS {
        return Err(invalid("the theme tokens are not valid"));
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PortalThemeRef {
    theme_id: Uuid,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreatePortalTheme {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tokens: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    copy_of: Option<Uuid>,
}

impl CreatePortalTheme {
    fn validate(&self) -> Result<(), GenesisError> {
        check_theme_name(&self.name)?;
        self.tokens.as_ref().map_or(Ok(()), check_theme_tokens)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdatePortalTheme {
    theme_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tokens: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remove_dark_palette: Option<bool>,
}

impl UpdatePortalTheme {
    fn validate(&self) -> Result<(), GenesisError> {
        if self.name.is_none() && self.tokens.is_none() && self.remove_dark_palette.is_none() {
            return Err(invalid("the update changes nothing"));
        }
        if let Some(name) = &self.name {
            check_theme_name(name)?;
        }
        if let Some(tokens) = &self.tokens {
            check_theme_tokens(tokens)?;
            if self.remove_dark_palette == Some(true) && tokens.get("darkColors").is_some() {
                return Err(invalid("the dark palette cannot be removed and set"));
            }
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ActivatePortalTheme {
    theme_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fill: Option<BTreeMap<PortalPageType, Value>>,
}

impl ActivatePortalTheme {
    fn validate(&self) -> Result<(), GenesisError> {
        self.fill
            .iter()
            .flat_map(BTreeMap::values)
            .try_for_each(check_page_tree)
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum EmailType {
    ResetPassword,
    MagicLink,
    EmailVerification,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ExportFormat {
    Json,
    Mjml,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListEmailTemplates {
    #[serde(default = "first_page")]
    page: u32,
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    search: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    email_type: Option<EmailType>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TemplateRef {
    id: Uuid,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TemplateVariables {
    email_type: EmailType,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportEmailTemplate {
    id: Uuid,
    format: ExportFormat,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateEmailTemplate {
    name: String,
    email_type: EmailType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mjml: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    structure: Option<Value>,
}

impl CreateEmailTemplate {
    fn validate(&self) -> Result<(), GenesisError> {
        check_template_name(&self.name)?;
        match (&self.mjml, &self.structure) {
            (Some(mjml), None) => {
                if mjml.trim().is_empty() || mjml.len() > MAX_TEMPLATE_BODY {
                    return Err(invalid("the template mjml is not valid"));
                }
                Ok(())
            }
            (None, Some(structure)) => {
                let size = serde_json::to_vec(structure).map_err(invalid)?.len();
                if !structure.is_object() || size > MAX_TEMPLATE_BODY {
                    return Err(invalid("the template structure is not valid"));
                }
                Ok(())
            }
            _ => Err(invalid("a template takes exactly one of mjml or structure")),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameEmailTemplate {
    id: Uuid,
    name: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateEmailTemplate {
    id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    structure: Value,
}

impl UpdateEmailTemplate {
    fn validate(&self) -> Result<(), GenesisError> {
        if let Some(name) = &self.name {
            check_template_name(name)?;
        }
        let size = serde_json::to_vec(&self.structure).map_err(invalid)?.len();
        if !self.structure.is_object() || size > MAX_TEMPLATE_BODY {
            return Err(invalid("the template structure is not valid"));
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListRoles {
    #[serde(default = "first_page")]
    page: u32,
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    search: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RoleRef {
    id: Uuid,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateRole {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    permissions: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateRole {
    id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "Option::is_none"
    )]
    description: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    require_mfa: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    permissions: Option<Vec<String>>,
}

impl UpdateRole {
    fn validate(&self) -> Result<(), GenesisError> {
        if self.name.is_none()
            && self.description.is_none()
            && self.require_mfa.is_none()
            && self.permissions.is_none()
        {
            return Err(invalid("the update changes nothing"));
        }
        if let Some(name) = &self.name {
            check_role_name(name)?;
        }
        if let Some(Some(description)) = &self.description {
            check_role_description(description)?;
        }
        if let Some(permissions) = &self.permissions {
            check_permissions(permissions)?;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListOrganisations {
    #[serde(default = "first_page")]
    page: u32,
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    search: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OrganisationRef {
    id: Uuid,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateOrganisation {
    name: String,
    alias: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    domain: Option<String>,
    #[serde(default = "enabled_by_default")]
    enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    redirect_url: Option<String>,
}

impl CreateOrganisation {
    fn validate(&self) -> Result<(), GenesisError> {
        check_organisation_name(&self.name)?;
        check_alias(&self.alias)?;
        if let Some(description) = &self.description {
            check_organisation_description(description)?;
        }
        if let Some(domain) = &self.domain {
            check_domain(domain)?;
        }
        if let Some(url) = &self.redirect_url {
            check_redirect_url(url)?;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateOrganisation {
    id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    alias: Option<String>,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "Option::is_none"
    )]
    description: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "Option::is_none"
    )]
    domain: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    enabled: Option<bool>,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "Option::is_none"
    )]
    redirect_url: Option<Option<String>>,
}

impl UpdateOrganisation {
    fn validate(&self) -> Result<(), GenesisError> {
        if self.name.is_none()
            && self.alias.is_none()
            && self.description.is_none()
            && self.domain.is_none()
            && self.enabled.is_none()
            && self.redirect_url.is_none()
        {
            return Err(invalid("the update changes nothing"));
        }
        if let Some(name) = &self.name {
            check_organisation_name(name)?;
        }
        if let Some(alias) = &self.alias {
            check_alias(alias)?;
        }
        if let Some(Some(description)) = &self.description {
            check_organisation_description(description)?;
        }
        if let Some(Some(domain)) = &self.domain {
            check_domain(domain)?;
        }
        if let Some(Some(url)) = &self.redirect_url {
            check_redirect_url(url)?;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateApplication {
    name: String,
    kind: ApplicationKind,
    client_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    redirect_uris: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    web_origins: Vec<String>,
}

fn nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RedirectEntry {
    value: String,
    enabled: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateApplication {
    id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    consent_required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    require_pkce: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    direct_access_grants_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    oauth_device_code_grant_enabled: Option<bool>,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "Option::is_none"
    )]
    access_token_lifetime: Option<Option<i64>>,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "Option::is_none"
    )]
    refresh_token_lifetime: Option<Option<i64>>,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "Option::is_none"
    )]
    id_token_lifetime: Option<Option<i64>>,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "Option::is_none"
    )]
    temporary_token_lifetime: Option<Option<i64>>,
    #[serde(
        default,
        deserialize_with = "nullable",
        skip_serializing_if = "Option::is_none"
    )]
    backchannel_logout_uri: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    backchannel_logout_session_required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    redirect_uris: Option<Vec<RedirectEntry>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    post_logout_redirect_uris: Option<Vec<RedirectEntry>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    web_origins: Option<Vec<String>>,
}

impl UpdateApplication {
    fn changes_nothing(&self) -> bool {
        self.name.is_none()
            && self.enabled.is_none()
            && self.consent_required.is_none()
            && self.require_pkce.is_none()
            && self.direct_access_grants_enabled.is_none()
            && self.oauth_device_code_grant_enabled.is_none()
            && self.access_token_lifetime.is_none()
            && self.refresh_token_lifetime.is_none()
            && self.id_token_lifetime.is_none()
            && self.temporary_token_lifetime.is_none()
            && self.backchannel_logout_uri.is_none()
            && self.backchannel_logout_session_required.is_none()
            && self.redirect_uris.is_none()
            && self.post_logout_redirect_uris.is_none()
            && self.web_origins.is_none()
    }

    fn validate(&self) -> Result<(), GenesisError> {
        if self.changes_nothing() {
            return Err(invalid("the update changes nothing"));
        }
        if let Some(name) = &self.name {
            check_name(name)?;
        }
        for lifetime in [
            self.access_token_lifetime,
            self.refresh_token_lifetime,
            self.id_token_lifetime,
            self.temporary_token_lifetime,
        ]
        .into_iter()
        .flatten()
        .flatten()
        {
            if !(1..=MAX_LIFETIME).contains(&lifetime) {
                return Err(invalid("a token lifetime is not valid"));
            }
        }
        if let Some(Some(uri)) = &self.backchannel_logout_uri {
            check_backchannel_logout_uri(uri)?;
        }
        for entries in [&self.redirect_uris, &self.post_logout_redirect_uris]
            .into_iter()
            .flatten()
        {
            check_redirect_entries(entries)?;
        }
        if let Some(origins) = &self.web_origins {
            check_web_origins(origins)?;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteApplication {
    id: Uuid,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RevealApplicationSecret {
    id: Uuid,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ApplicationKind {
    Spa,
    Native,
    Web,
    M2m,
}

impl Operation {
    fn validate(&self) -> Result<(), GenesisError> {
        match self {
            Self::CreateApplication(CreateApplication {
                name,
                kind,
                client_id,
                redirect_uris,
                web_origins,
            }) => {
                check_name(name)?;
                check_client_id(client_id)?;
                check_redirect_uris(redirect_uris)?;
                check_web_origins(web_origins)?;
                if *kind == ApplicationKind::M2m
                    && (!redirect_uris.is_empty() || !web_origins.is_empty())
                {
                    return Err(invalid("a machine application takes no redirect or origin"));
                }
                Ok(())
            }
            Self::UpdateApplication(update) => update.validate(),
            Self::CreateRole(CreateRole {
                name,
                description,
                permissions,
            }) => {
                check_role_name(name)?;
                if let Some(description) = description {
                    check_role_description(description)?;
                }
                check_permissions(permissions)
            }
            Self::UpdateRole(update) => update.validate(),
            Self::CreateOrganisation(create) => create.validate(),
            Self::UpdateOrganisation(update) => update.validate(),
            Self::CreateEmailTemplate(create) => create.validate(),
            Self::RenameEmailTemplate(RenameEmailTemplate { name, .. }) => {
                check_template_name(name)
            }
            Self::UpdateEmailTemplate(update) => update.validate(),
            Self::PutPortalPage(put) => put.validate(),
            Self::CreatePortalTheme(create) => create.validate(),
            Self::UpdatePortalTheme(update) => update.validate(),
            Self::ActivatePortalTheme(activate) => activate.validate(),
            _ => Ok(()),
        }
    }
}

fn check_name(name: &str) -> Result<(), GenesisError> {
    let length = name.chars().count();
    if name.trim() != name || !(1..=MAX_NAME).contains(&length) || has_control(name) {
        return Err(invalid("the application name is not valid"));
    }
    Ok(())
}

fn check_role_name(name: &str) -> Result<(), GenesisError> {
    let length = name.chars().count();
    if name.trim() != name || !(1..=MAX_NAME).contains(&length) || has_control(name) {
        return Err(invalid("the role name is not valid"));
    }
    Ok(())
}

fn check_organisation_name(name: &str) -> Result<(), GenesisError> {
    let length = name.chars().count();
    if name.trim() != name || !(1..=MAX_NAME).contains(&length) || has_control(name) {
        return Err(invalid("the organisation name is not valid"));
    }
    Ok(())
}

fn check_organisation_description(description: &str) -> Result<(), GenesisError> {
    if description.chars().count() > MAX_ORGANISATION_DESCRIPTION || has_control(description) {
        return Err(invalid("the organisation description is not valid"));
    }
    Ok(())
}

fn check_alias(alias: &str) -> Result<(), GenesisError> {
    let mut bytes = alias.bytes();
    let first_ok = bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit());
    let rest_ok =
        bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    if !first_ok || !rest_ok || alias.len() > MAX_ALIAS {
        return Err(invalid("the organisation alias is not valid"));
    }
    Ok(())
}

fn check_domain(domain: &str) -> Result<(), GenesisError> {
    let valid = domain.len() <= MAX_DOMAIN
        && domain.split('.').all(|label| {
            (1..=MAX_DOMAIN_LABEL).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        });
    if !valid {
        return Err(invalid("the organisation domain is not valid"));
    }
    Ok(())
}

fn check_redirect_url(url: &str) -> Result<(), GenesisError> {
    let https = strip_scheme(url, "https://").is_some_and(|rest| !rest.is_empty());
    if !(https || is_loopback_http(url)) || !is_redirect_uri(url) {
        return Err(invalid("the organisation redirect URL is not valid"));
    }
    Ok(())
}

fn enabled_by_default() -> bool {
    true
}

fn check_template_name(name: &str) -> Result<(), GenesisError> {
    let length = name.chars().count();
    if name.trim() != name || !(1..=MAX_NAME).contains(&length) || has_control(name) {
        return Err(invalid("the template name is not valid"));
    }
    Ok(())
}

fn check_role_description(description: &str) -> Result<(), GenesisError> {
    if description.chars().count() > MAX_ROLE_DESCRIPTION || has_control(description) {
        return Err(invalid("the role description is not valid"));
    }
    Ok(())
}

fn check_permissions(permissions: &[String]) -> Result<(), GenesisError> {
    let valid = permissions.len() <= MAX_PERMISSIONS
        && permissions.iter().enumerate().all(|(index, permission)| {
            (1..=MAX_PERMISSION).contains(&permission.len())
                && permission.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b':' | b'-')
                })
                && !permissions[..index].contains(permission)
        });
    if !valid {
        return Err(invalid("the permissions are not valid"));
    }
    Ok(())
}

fn check_client_id(client_id: &str) -> Result<(), GenesisError> {
    let mut bytes = client_id.bytes();
    let first_ok = bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit());
    let rest_ok = bytes.all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
    });
    if !first_ok || !rest_ok || client_id.len() > MAX_CLIENT_ID {
        return Err(invalid("the client id is not valid"));
    }
    Ok(())
}

fn check_redirect_uris(uris: &[String]) -> Result<(), GenesisError> {
    if uris.len() > MAX_LIST || !uris.iter().all(|uri| is_redirect_uri(uri)) {
        return Err(invalid("the redirect URIs are not valid"));
    }
    Ok(())
}

fn check_redirect_entries(entries: &[RedirectEntry]) -> Result<(), GenesisError> {
    if entries.len() > MAX_LIST || !entries.iter().all(|entry| is_redirect_uri(&entry.value)) {
        return Err(invalid("the redirect URIs are not valid"));
    }
    Ok(())
}

fn check_backchannel_logout_uri(uri: &str) -> Result<(), GenesisError> {
    let https = strip_scheme(uri, "https://").is_some_and(|rest| !rest.is_empty());
    if !(https || is_loopback_http(uri)) || !is_redirect_uri(uri) {
        return Err(invalid("the backchannel logout URI is not valid"));
    }
    Ok(())
}

fn strip_scheme<'a>(uri: &'a str, prefix: &str) -> Option<&'a str> {
    uri.get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &uri[prefix.len()..])
}

fn is_loopback_http(uri: &str) -> bool {
    let Some(rest) = strip_scheme(uri, "http://") else {
        return false;
    };
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    let host = if authority.starts_with('[') {
        authority
            .split_once(']')
            .map_or("", |(host, _)| &authority[..=host.len()])
    } else {
        authority
            .rsplit_once(':')
            .map_or(authority, |(host, _)| host)
    };
    host.eq_ignore_ascii_case("localhost")
        || host == "[::1]"
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|address| address.is_loopback())
}

fn check_web_origins(origins: &[String]) -> Result<(), GenesisError> {
    if origins.len() > MAX_LIST || !origins.iter().all(|origin| is_web_origin(origin)) {
        return Err(invalid("the web origins are not valid"));
    }
    Ok(())
}

fn has_control(value: &str) -> bool {
    value.chars().any(char::is_control)
}

fn split_scheme(value: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = value.split_once(':')?;
    let mut chars = scheme.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    valid.then_some((scheme, rest))
}

fn is_redirect_uri(uri: &str) -> bool {
    uri.len() <= MAX_URI
        && !has_control(uri)
        && !uri.contains(['#', ' '])
        && split_scheme(uri).is_some_and(|(_, rest)| !rest.is_empty())
}

fn is_web_origin(origin: &str) -> bool {
    origin.len() <= MAX_URI
        && !has_control(origin)
        && split_scheme(origin).is_some_and(|(_, rest)| {
            rest.strip_prefix("//").is_some_and(|authority| {
                !authority.is_empty() && !authority.contains(['/', '?', '#', '@', ' '])
            })
        })
}

fn first_page() -> u32 {
    DEFAULT_PAGE
}

fn default_limit() -> u32 {
    DEFAULT_LIMIT
}

#[derive(Serialize, Deserialize)]
struct SealingKey {
    kty: String,
    n: String,
    e: String,
    alg: String,
}

#[derive(Deserialize)]
struct RawIamRequest {
    deployment_id: Uuid,
    namespace: String,
    request_id: Uuid,
    realm: String,
    operation: Operation,
    sealing_key: SealingKey,
    expires_at: DateTime<Utc>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct IamRequestEntry {
    pub request_id: String,
    pub realm: String,
    pub operation: String,
    pub sealing_key: String,
    pub expires_at: DateTime<Utc>,
}

impl fmt::Debug for IamRequestEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("IamRequestEntry")
            .field("request_id", &self.request_id)
            .field("realm", &self.realm)
            .field("operation", &"<redacted>")
            .field("sealing_key", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IamRequestPayloadV1 {
    pub deployment_id: Uuid,
    pub namespace: String,
    pub entry: IamRequestEntry,
}

impl IamRequestPayloadV1 {
    pub fn from_value(payload: &Value) -> Result<Self, GenesisError> {
        let raw = RawIamRequest::deserialize(payload).map_err(invalid)?;

        if !is_secret_key(&raw.realm) {
            return Err(invalid("realm must be a non-empty plain name"));
        }
        if raw.sealing_key.kty != KEY_TYPE || raw.sealing_key.alg != KEY_ALGORITHM {
            return Err(invalid("the sealing key must be an RSA-OAEP-256 key"));
        }
        if raw.sealing_key.n.is_empty() || raw.sealing_key.e.is_empty() {
            return Err(invalid("the sealing key has no modulus or exponent"));
        }

        raw.operation.validate()?;

        Ok(Self {
            deployment_id: raw.deployment_id,
            namespace: raw.namespace,
            entry: IamRequestEntry {
                request_id: raw.request_id.hyphenated().to_string(),
                realm: raw.realm,
                operation: serde_json::to_string(&raw.operation).map_err(invalid)?,
                sealing_key: serde_json::to_string(&raw.sealing_key).map_err(invalid)?,
                expires_at: raw.expires_at,
            },
        })
    }
}

fn invalid(message: impl ToString) -> GenesisError {
    GenesisError::InvalidPayload {
        message: message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const DEPLOYMENT: Uuid = Uuid::from_u128(1);
    const REQUEST: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a11";
    const APP: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a22";

    fn payload(operation: Value) -> Value {
        json!({
            "deployment_id": DEPLOYMENT,
            "namespace": "tenant-a",
            "request_id": REQUEST,
            "realm": "master",
            "operation": operation,
            "sealing_key": { "kty": "RSA", "n": "AQAB", "e": "AQAB", "alg": "RSA-OAEP-256" },
            "expires_at": "2026-10-24T12:05:00Z",
        })
    }

    fn list() -> Value {
        payload(json!({ "type": "applications.list", "page": 2, "limit": 50, "search": "web" }))
    }

    fn parse(value: &Value) -> Result<IamRequestPayloadV1, GenesisError> {
        IamRequestPayloadV1::from_value(value)
    }

    #[test]
    fn a_list_request_becomes_an_entry_with_the_operation_as_a_json_string() {
        let parsed = parse(&list()).expect("valid");

        assert_eq!(parsed.deployment_id, DEPLOYMENT);
        assert_eq!(parsed.namespace, "tenant-a");
        assert_eq!(parsed.entry.request_id, REQUEST);
        assert_eq!(parsed.entry.realm, "master");
        let operation: Value = serde_json::from_str(&parsed.entry.operation).unwrap();
        assert_eq!(
            operation,
            json!({ "type": "applications.list", "page": 2, "limit": 50, "search": "web" })
        );
        assert_eq!(
            parsed.entry.expires_at.to_rfc3339(),
            "2026-10-24T12:05:00+00:00"
        );
    }

    #[test]
    fn a_list_without_page_limit_or_search_takes_the_defaults() {
        let parsed = parse(&payload(json!({ "type": "applications.list" }))).expect("valid");

        let operation: Value = serde_json::from_str(&parsed.entry.operation).unwrap();
        assert_eq!(
            operation,
            json!({ "type": "applications.list", "page": 1, "limit": 25 })
        );
    }

    #[test]
    fn a_get_carries_the_application_id() {
        let parsed =
            parse(&payload(json!({ "type": "applications.get", "id": APP }))).expect("valid");

        let operation: Value = serde_json::from_str(&parsed.entry.operation).unwrap();
        assert_eq!(operation, json!({ "type": "applications.get", "id": APP }));
    }

    #[test]
    fn issuing_admin_access_carries_its_type_alone() {
        let parsed = parse(&payload(json!({ "type": "admin_access.issue" }))).expect("valid");

        let operation: Value = serde_json::from_str(&parsed.entry.operation).unwrap();
        assert_eq!(operation, json!({ "type": "admin_access.issue" }));
    }

    #[test]
    fn issuing_an_admin_user_carries_its_email() {
        let parsed = parse(&payload(
            json!({ "type": "admin_user.issue", "email": "alice@acme.test" }),
        ))
        .expect("valid");

        let operation: Value = serde_json::from_str(&parsed.entry.operation).unwrap();
        assert_eq!(
            operation,
            json!({ "type": "admin_user.issue", "email": "alice@acme.test" })
        );
        assert!(parse(&payload(json!({ "type": "admin_user.issue" }))).is_err());
    }

    #[test]
    fn spec_realms_create_r7_the_relay_keeps_the_name_and_the_display_name() {
        let parsed = parse(&payload(
            json!({ "type": "realms.create", "name": "partners", "display_name": "Acme" }),
        ))
        .expect("valid");

        let operation: Value = serde_json::from_str(&parsed.entry.operation).unwrap();
        assert_eq!(
            operation,
            json!({ "type": "realms.create", "name": "partners", "display_name": "Acme" })
        );
        let bare = parse(&payload(
            json!({ "type": "realms.create", "name": "partners" }),
        ))
        .expect("valid");
        let operation: Value = serde_json::from_str(&bare.entry.operation).unwrap();
        assert_eq!(
            operation,
            json!({ "type": "realms.create", "name": "partners" })
        );
        assert!(parse(&payload(json!({ "type": "realms.create" }))).is_err());
        assert!(!format!("{parsed:?}").contains("partners"));
    }

    #[test]
    fn the_sealing_key_keeps_only_the_four_public_fields() {
        let mut value = list();
        value["sealing_key"]["ext"] = json!(true);
        value["sealing_key"]["key_ops"] = json!(["encrypt"]);
        value["sealing_key"]["d"] = json!("must-not-be-here");

        let parsed = parse(&value).expect("valid");

        let key: Value = serde_json::from_str(&parsed.entry.sealing_key).unwrap();
        assert_eq!(
            key,
            json!({ "kty": "RSA", "n": "AQAB", "e": "AQAB", "alg": "RSA-OAEP-256" })
        );
        assert!(!parsed.entry.sealing_key.contains("must-not-be-here"));
    }

    #[test]
    fn a_request_id_in_another_spelling_is_stored_lowercase_and_hyphenated() {
        let mut value = list();
        value["request_id"] = json!("0B9AD3C44A5F4C3B8D570B2D6D9E1A11");

        assert_eq!(parse(&value).expect("valid").entry.request_id, REQUEST);
    }

    #[test]
    fn each_user_operation_is_kept_as_its_json_string() {
        for body in [
            json!({ "type": "users.list", "page": 2, "limit": 50, "search": "al" }),
            json!({ "type": "users.get", "id": APP }),
            json!({ "type": "users.create", "email": "a@acme.test", "firstname": "A", "lastname": "B" }),
            json!({ "type": "users.create", "email": "a@acme.test" }),
            json!({ "type": "users.set_enabled", "id": APP, "enabled": false }),
            json!({ "type": "users.reset_password", "id": APP }),
            json!({ "type": "users.unlock", "id": APP }),
            json!({ "type": "users.revoke_sessions", "id": APP }),
            json!({ "type": "users.delete", "id": APP }),
        ] {
            let parsed = parse(&payload(body.clone())).expect("valid");
            let stored: Value = serde_json::from_str(&parsed.entry.operation).unwrap();
            assert_eq!(stored, body);
        }
    }

    #[test]
    fn a_users_list_without_parameters_takes_the_defaults() {
        let parsed = parse(&payload(json!({ "type": "users.list" }))).expect("valid");

        let stored: Value = serde_json::from_str(&parsed.entry.operation).unwrap();
        assert_eq!(
            stored,
            json!({ "type": "users.list", "page": 1, "limit": 25 })
        );
    }

    #[test]
    fn what_is_not_a_named_operation_is_refused() {
        for operation in [
            json!({ "type": "applications.remove", "id": APP }),
            json!({ "type": "users.purge" }),
            json!({ "type": "users.get" }),
            json!({ "type": "users.get", "id": "../../admin" }),
            json!({ "type": "users.create" }),
            json!({ "type": "users.set_enabled", "id": APP }),
            json!({ "type": "applications.get" }),
            json!({ "type": "applications.get", "id": "../../admin" }),
            json!({ "path": "/realms/master/clients" }),
            json!("applications.list"),
        ] {
            assert!(
                matches!(
                    parse(&payload(operation.clone())),
                    Err(GenesisError::InvalidPayload { .. })
                ),
                "{operation}"
            );
        }
    }

    #[test]
    fn a_key_that_is_not_an_rsa_oaep_256_key_is_refused() {
        for (field, value) in [("kty", "EC"), ("alg", "RSA-OAEP"), ("n", ""), ("e", "")] {
            let mut bad = list();
            bad["sealing_key"][field] = json!(value);
            assert!(parse(&bad).is_err(), "{field}={value}");
        }
        let mut missing = list();
        missing["sealing_key"] = json!({ "kty": "RSA" });
        assert!(parse(&missing).is_err());
    }

    #[test]
    fn a_payload_with_an_unusable_identifier_or_date_is_refused() {
        for (field, value) in [
            ("request_id", json!("not-a-uuid")),
            ("deployment_id", json!("nope")),
            ("realm", json!("a/b")),
            ("realm", json!("")),
            ("expires_at", json!("soon")),
            ("expires_at", json!(null)),
            ("namespace", json!(7)),
        ] {
            let mut bad = list();
            bad[field] = value.clone();
            assert!(parse(&bad).is_err(), "{field}={value}");
        }
    }

    #[test]
    fn the_search_term_and_the_key_never_reach_a_log_line() {
        let parsed = parse(&list()).expect("valid");

        let shown = format!("{parsed:?}");

        assert!(!shown.contains("web"));
        assert!(!shown.contains("AQAB"));
        assert!(shown.contains(REQUEST));
    }

    fn app_bodies() -> Vec<Value> {
        vec![
            json!({
                "type": "applications.create", "name": "My App", "kind": "spa",
                "client_id": "my-app-a1b2c3", "redirect_uris": ["https://a.test/cb"],
                "web_origins": ["https://a.test"]
            }),
            json!({ "type": "applications.create", "name": "Job", "kind": "m2m", "client_id": "job" }),
            json!({
                "type": "applications.create", "name": "App", "kind": "native",
                "client_id": "app", "redirect_uris": ["com.acme.app:/cb"]
            }),
            json!({ "type": "applications.create", "name": "Site", "kind": "spa", "client_id": "site" }),
            json!({ "type": "applications.create", "name": "Mobile", "kind": "native", "client_id": "mobile" }),
            json!({ "type": "applications.create", "name": "Back", "kind": "web", "client_id": "back" }),
            json!({ "type": "applications.update", "id": APP, "name": "New", "enabled": false }),
            json!({
                "type": "applications.update", "id": APP, "redirect_uris": [], "web_origins": []
            }),
            json!({ "type": "applications.delete", "id": APP }),
            json!({ "type": "applications.reveal_secret", "id": APP }),
            full_update(),
            json!({ "type": "applications.update", "id": APP, "backchannel_logout_uri": null }),
            json!({
                "type": "applications.update", "id": APP,
                "access_token_lifetime": null, "temporary_token_lifetime": 1
            }),
            json!({
                "type": "applications.update", "id": APP,
                "post_logout_redirect_uris": [{ "value": "https://a.test/bye", "enabled": true }]
            }),
        ]
    }

    fn full_update() -> Value {
        json!({
            "type": "applications.update", "id": APP, "name": "New", "enabled": true,
            "consent_required": true, "require_pkce": false,
            "direct_access_grants_enabled": true,
            "oauth_device_code_grant_enabled": false,
            "access_token_lifetime": 300, "refresh_token_lifetime": null,
            "id_token_lifetime": 60, "temporary_token_lifetime": 2592000,
            "backchannel_logout_uri": "https://a.test/logout",
            "backchannel_logout_session_required": true,
            "redirect_uris": [
                { "value": "https://a.test/cb", "enabled": false },
                { "value": "https://a.test/cb2", "enabled": true }
            ],
            "post_logout_redirect_uris": [{ "value": "https://a.test/bye", "enabled": true }],
            "web_origins": ["https://a.test"]
        })
    }

    #[test]
    fn spec_iam_applications_2_each_application_body_round_trips_unchanged() {
        for body in app_bodies() {
            let parsed = parse(&payload(body.clone())).expect("valid");
            let stored: Value = serde_json::from_str(&parsed.entry.operation).unwrap();
            assert_eq!(stored, body);
        }
    }

    #[test]
    fn spec_iam_applications_2_an_empty_create_list_is_omitted_like_the_domain_does() {
        let parsed = parse(&payload(json!({
            "type": "applications.create", "name": "Job", "kind": "m2m",
            "client_id": "job", "redirect_uris": []
        })))
        .expect("valid");

        assert_eq!(
            parsed.entry.operation,
            r#"{"type":"applications.create","name":"Job","kind":"m2m","client_id":"job"}"#
        );
    }

    #[test]
    fn spec_iam_applications_2_an_invalid_application_body_is_refused() {
        let uris = |n: usize| {
            (0..n)
                .map(|i| format!("https://a.test/{i}"))
                .collect::<Vec<_>>()
        };
        let create = |extra: Value| {
            let mut body = json!({
                "type": "applications.create", "name": "App", "kind": "web",
                "client_id": "app", "redirect_uris": ["https://a.test/cb"]
            });
            for (key, value) in extra.as_object().unwrap() {
                body[key] = value.clone();
            }
            body
        };
        let bad = vec![
            create(json!({ "extra": 1 })),
            create(json!({ "kind": "mcp" })),
            create(json!({ "name": "" })),
            create(json!({ "name": " x " })),
            create(json!({ "name": "x".repeat(101) })),
            create(json!({ "name": "a\nb" })),
            create(json!({ "client_id": "" })),
            create(json!({ "client_id": "App" })),
            create(json!({ "client_id": "-app" })),
            create(json!({ "client_id": "a".repeat(64) })),
            create(json!({ "redirect_uris": uris(11) })),
            create(json!({ "redirect_uris": ["https://a.test/cb#frag"] })),
            create(json!({ "redirect_uris": ["not a uri"] })),
            create(json!({ "redirect_uris": [format!("https://a.test/{}", "x".repeat(2048))] })),
            create(json!({ "web_origins": ["https://a.test/path"] })),
            create(json!({ "web_origins": ["a.test"] })),
            create(
                json!({ "web_origins": (0..11).map(|i| format!("https://a{i}.test")).collect::<Vec<_>>() }),
            ),
            create(json!({ "kind": "m2m" })),
            json!({ "type": "applications.create", "name": "A", "kind": "m2m" }),
            json!({ "type": "applications.update", "id": APP }),
            json!({ "type": "applications.update", "id": APP, "kind": "spa", "name": "A" }),
            json!({ "type": "applications.update", "id": APP, "name": "" }),
            json!({ "type": "applications.update", "id": APP, "redirect_uris": uris(11) }),
            json!({ "type": "applications.update", "id": "../../admin", "name": "A" }),
            json!({ "type": "applications.delete" }),
            json!({ "type": "applications.delete", "id": APP, "force": true }),
        ];
        for body in bad {
            assert!(
                matches!(
                    parse(&payload(body.clone())),
                    Err(GenesisError::InvalidPayload { .. })
                ),
                "{body}"
            );
        }
    }

    #[test]
    fn spec_iam_application_detail_3_the_extended_update_keeps_the_domain_field_order() {
        let parsed = parse(&payload(full_update())).expect("valid");

        assert_eq!(
            parsed.entry.operation,
            format!(
                concat!(
                    r#"{{"type":"applications.update","id":"{app}","name":"New","enabled":true,"#,
                    r#""consent_required":true,"require_pkce":false,"#,
                    r#""direct_access_grants_enabled":true,"oauth_device_code_grant_enabled":false,"#,
                    r#""access_token_lifetime":300,"refresh_token_lifetime":null,"#,
                    r#""id_token_lifetime":60,"temporary_token_lifetime":2592000,"#,
                    r#""backchannel_logout_uri":"https://a.test/logout","#,
                    r#""backchannel_logout_session_required":true,"#,
                    r#""redirect_uris":[{{"value":"https://a.test/cb","enabled":false}},"#,
                    r#"{{"value":"https://a.test/cb2","enabled":true}}],"#,
                    r#""post_logout_redirect_uris":[{{"value":"https://a.test/bye","enabled":true}}],"#,
                    r#""web_origins":["https://a.test"]}}"#
                ),
                app = APP
            )
        );
        assert_eq!(
            parse(&payload(
                json!({ "type": "applications.reveal_secret", "id": APP })
            ))
            .expect("valid")
            .entry
            .operation,
            format!(r#"{{"type":"applications.reveal_secret","id":"{APP}"}}"#)
        );
    }

    #[test]
    fn spec_iam_application_detail_3_an_invalid_extended_update_is_refused() {
        let update = |extra: Value| {
            let mut body = json!({ "type": "applications.update", "id": APP });
            for (key, value) in extra.as_object().unwrap() {
                body[key] = value.clone();
            }
            body
        };
        let entries = |n: usize| {
            (0..n)
                .map(|i| json!({ "value": format!("https://a.test/{i}"), "enabled": true }))
                .collect::<Vec<_>>()
        };
        let bad = vec![
            update(json!({ "access_token_lifetime": 0 })),
            update(json!({ "refresh_token_lifetime": 2592001 })),
            update(json!({ "id_token_lifetime": -1 })),
            update(json!({ "temporary_token_lifetime": "300" })),
            update(json!({ "backchannel_logout_uri": "http://a.test/logout" })),
            update(json!({ "backchannel_logout_uri": "ftp://a.test/logout" })),
            update(json!({ "backchannel_logout_uri": "https://" })),
            update(json!({ "backchannel_logout_uri": "http://localhost.evil.test/x" })),
            update(
                json!({ "backchannel_logout_uri": format!("https://a.test/{}", "x".repeat(2048)) }),
            ),
            update(json!({ "redirect_uris": entries(11) })),
            update(json!({ "post_logout_redirect_uris": entries(11) })),
            update(
                json!({ "post_logout_redirect_uris": [{ "value": "not a uri", "enabled": true }] }),
            ),
            update(
                json!({ "redirect_uris": [{ "value": "https://a.test/cb", "enabled": true, "x": 1 }] }),
            ),
            update(json!({ "redirect_uris": ["https://a.test/cb"] })),
            update(json!({ "scopes": [] })),
            json!({ "type": "applications.reveal_secret" }),
            json!({ "type": "applications.reveal_secret", "id": "../../admin" }),
            json!({ "type": "applications.reveal_secret", "id": APP, "force": true }),
        ];
        for body in bad {
            assert!(
                matches!(
                    parse(&payload(body.clone())),
                    Err(GenesisError::InvalidPayload { .. })
                ),
                "{body}"
            );
        }
        for good in [
            update(json!({ "backchannel_logout_uri": "http://localhost:3000/logout" })),
            update(json!({ "backchannel_logout_uri": "http://127.0.0.1/logout" })),
            update(json!({ "backchannel_logout_uri": "http://127.0.0.2:81/logout" })),
            update(json!({ "backchannel_logout_uri": "http://[::1]:8080/logout" })),
        ] {
            assert!(parse(&payload(good.clone())).is_ok(), "{good}");
        }
    }

    fn role_bodies() -> Vec<Value> {
        vec![
            json!({ "type": "roles.list", "page": 2, "limit": 50, "search": "aud" }),
            json!({ "type": "roles.get", "id": APP }),
            json!({ "type": "roles.create", "name": "Auditor" }),
            json!({
                "type": "roles.create", "name": "Auditor", "description": "Reads",
                "permissions": ["audit:read", "a.b-c_d"]
            }),
            json!({ "type": "roles.create", "name": "Auditor", "description": "" }),
            json!({
                "type": "roles.update", "id": APP, "name": "New", "description": null,
                "require_mfa": true, "permissions": []
            }),
            json!({ "type": "roles.update", "id": APP, "description": "Reads" }),
            json!({ "type": "roles.update", "id": APP, "require_mfa": false }),
            json!({ "type": "roles.update", "id": APP, "permissions": ["a", "b"] }),
            json!({ "type": "roles.delete", "id": APP }),
        ]
    }

    #[test]
    fn spec_iam_roles_2_each_role_body_round_trips_unchanged() {
        for body in role_bodies() {
            let parsed = parse(&payload(body.clone())).expect("valid");
            let stored: Value = serde_json::from_str(&parsed.entry.operation).unwrap();
            assert_eq!(stored, body);
        }
    }

    #[test]
    fn spec_iam_roles_2_a_list_takes_the_defaults_and_an_empty_permission_list_is_omitted() {
        let list = parse(&payload(json!({ "type": "roles.list" }))).expect("valid");
        let create = parse(&payload(
            json!({ "type": "roles.create", "name": "R", "permissions": [] }),
        ))
        .expect("valid");

        assert_eq!(
            list.entry.operation,
            r#"{"type":"roles.list","page":1,"limit":25}"#
        );
        assert_eq!(
            create.entry.operation,
            r#"{"type":"roles.create","name":"R"}"#
        );
    }

    #[test]
    fn spec_iam_roles_2_the_update_keeps_the_domain_field_order() {
        let parsed = parse(&payload(json!({
            "type": "roles.update", "id": APP, "name": "New", "description": null,
            "require_mfa": true, "permissions": ["a"]
        })))
        .expect("valid");

        assert_eq!(
            parsed.entry.operation,
            format!(
                concat!(
                    r#"{{"type":"roles.update","id":"{app}","name":"New","description":null,"#,
                    r#""require_mfa":true,"permissions":["a"]}}"#
                ),
                app = APP
            )
        );
    }

    #[test]
    fn spec_iam_roles_2_an_invalid_role_body_is_refused() {
        let create = |extra: Value| {
            let mut body = json!({ "type": "roles.create", "name": "Auditor" });
            for (key, value) in extra.as_object().unwrap() {
                body[key] = value.clone();
            }
            body
        };
        let update = |extra: Value| {
            let mut body = json!({ "type": "roles.update", "id": APP });
            for (key, value) in extra.as_object().unwrap() {
                body[key] = value.clone();
            }
            body
        };
        let many: Vec<String> = (0..101).map(|i| format!("p{i}")).collect();
        let bad = vec![
            create(json!({ "extra": 1 })),
            create(json!({ "name": "" })),
            create(json!({ "name": " x " })),
            create(json!({ "name": "x".repeat(101) })),
            create(json!({ "name": "a\nb" })),
            create(json!({ "description": "x".repeat(501) })),
            create(json!({ "description": "a\tb" })),
            create(json!({ "permissions": ["a b"] })),
            create(json!({ "permissions": [""] })),
            create(json!({ "permissions": ["x".repeat(65)] })),
            create(json!({ "permissions": many })),
            create(json!({ "permissions": ["a", "a"] })),
            create(json!({ "require_mfa": true })),
            json!({ "type": "roles.create" }),
            update(json!({})),
            update(json!({ "name": "" })),
            update(json!({ "description": "x".repeat(501) })),
            update(json!({ "permissions": ["a/b"] })),
            update(json!({ "client_id": "x" })),
            json!({ "type": "roles.update", "id": "../../admin", "name": "A" }),
            json!({ "type": "roles.get" }),
            json!({ "type": "roles.get", "id": "../../admin" }),
            json!({ "type": "roles.delete" }),
            json!({ "type": "roles.delete", "id": APP, "force": true }),
        ];
        for body in bad {
            assert!(
                matches!(
                    parse(&payload(body.clone())),
                    Err(GenesisError::InvalidPayload { .. })
                ),
                "{body}"
            );
        }
    }

    fn organisation_bodies() -> Vec<Value> {
        vec![
            json!({ "type": "organisations.list", "page": 2, "limit": 50, "search": "ac" }),
            json!({ "type": "organisations.get", "id": APP }),
            json!({ "type": "organisations.create", "name": "Acme", "alias": "acme", "enabled": true }),
            json!({
                "type": "organisations.create", "name": "Acme", "alias": "a-1",
                "description": "Customer", "domain": "mail.acme.com", "enabled": false,
                "redirect_url": "https://acme.com/cb"
            }),
            json!({
                "type": "organisations.create", "name": "Acme", "alias": "acme",
                "description": "", "enabled": true, "redirect_url": "http://localhost:3000/cb"
            }),
            json!({
                "type": "organisations.update", "id": APP, "name": "New", "alias": "new",
                "description": null, "domain": null, "enabled": true, "redirect_url": null
            }),
            json!({ "type": "organisations.update", "id": APP, "description": "Reads" }),
            json!({ "type": "organisations.update", "id": APP, "domain": "acme.com" }),
            json!({ "type": "organisations.update", "id": APP, "enabled": false }),
            json!({ "type": "organisations.update", "id": APP, "redirect_url": "https://a.com/x" }),
            json!({ "type": "organisations.update", "id": APP, "redirect_url": "HTTPS://a.com/x" }),
            json!({ "type": "organisations.update", "id": APP, "redirect_url": "HTTP://localhost/cb" }),
            json!({ "type": "organisations.delete", "id": APP }),
        ]
    }

    #[test]
    fn spec_iam_organisations_2_each_body_round_trips_unchanged() {
        for body in organisation_bodies() {
            let parsed = parse(&payload(body.clone())).expect("valid");
            let stored: Value = serde_json::from_str(&parsed.entry.operation).unwrap();
            assert_eq!(stored, body);
        }
    }

    #[test]
    fn spec_iam_organisations_2_a_list_takes_the_defaults_and_a_create_enables() {
        let list = parse(&payload(json!({ "type": "organisations.list" }))).expect("valid");
        let create = parse(&payload(
            json!({ "type": "organisations.create", "name": "A", "alias": "a" }),
        ))
        .expect("valid");

        assert_eq!(
            list.entry.operation,
            r#"{"type":"organisations.list","page":1,"limit":25}"#
        );
        assert_eq!(
            create.entry.operation,
            r#"{"type":"organisations.create","name":"A","alias":"a","enabled":true}"#
        );
    }

    #[test]
    fn spec_iam_organisations_2_the_bodies_keep_the_domain_field_order() {
        let create = parse(&payload(json!({
            "type": "organisations.create", "name": "Acme", "alias": "acme",
            "description": "D", "domain": "acme.com", "enabled": false,
            "redirect_url": "https://acme.com/cb"
        })))
        .expect("valid");
        let update = parse(&payload(json!({
            "type": "organisations.update", "id": APP, "name": "New", "alias": "new",
            "description": null, "domain": "a.com", "enabled": true, "redirect_url": null
        })))
        .expect("valid");

        assert_eq!(
            create.entry.operation,
            concat!(
                r#"{"type":"organisations.create","name":"Acme","alias":"acme","#,
                r#""description":"D","domain":"acme.com","enabled":false,"#,
                r#""redirect_url":"https://acme.com/cb"}"#
            )
        );
        assert_eq!(
            update.entry.operation,
            format!(
                concat!(
                    r#"{{"type":"organisations.update","id":"{app}","name":"New","alias":"new","#,
                    r#""description":null,"domain":"a.com","enabled":true,"redirect_url":null}}"#
                ),
                app = APP
            )
        );
    }

    #[test]
    fn spec_iam_organisations_2_an_invalid_body_is_refused() {
        let create = |extra: Value| {
            let mut body =
                json!({ "type": "organisations.create", "name": "Acme", "alias": "acme" });
            for (key, value) in extra.as_object().unwrap() {
                body[key] = value.clone();
            }
            body
        };
        let update = |extra: Value| {
            let mut body = json!({ "type": "organisations.update", "id": APP });
            for (key, value) in extra.as_object().unwrap() {
                body[key] = value.clone();
            }
            body
        };
        let bad = vec![
            create(json!({ "extra": 1 })),
            create(json!({ "name": "" })),
            create(json!({ "name": " x " })),
            create(json!({ "name": "x".repeat(101) })),
            create(json!({ "name": "a\nb" })),
            create(json!({ "alias": "" })),
            create(json!({ "alias": "Acme" })),
            create(json!({ "alias": "-a" })),
            create(json!({ "alias": "a_b" })),
            create(json!({ "alias": "a".repeat(64) })),
            create(json!({ "description": "x".repeat(501) })),
            create(json!({ "description": "a\tb" })),
            create(json!({ "domain": "" })),
            create(json!({ "domain": "Acme.com" })),
            create(json!({ "domain": "a..com" })),
            create(json!({ "domain": "-a.com" })),
            create(json!({ "domain": "a.com/x" })),
            create(json!({ "domain": "a b.com" })),
            create(json!({ "domain": format!("{}.com", "a".repeat(64)) })),
            create(json!({ "domain": "a".repeat(254) })),
            create(json!({ "redirect_url": "" })),
            create(json!({ "redirect_url": "http://acme.com/cb" })),
            create(json!({ "redirect_url": "https://acme.com/cb#x" })),
            create(json!({ "redirect_url": "myapp://cb" })),
            create(json!({ "redirect_url": "https://" })),
            create(json!({ "redirect_url": format!("https://a.com/{}", "a".repeat(2048)) })),
            create(json!({ "enabled": "yes" })),
            create(json!({ "members": [] })),
            json!({ "type": "organisations.create", "name": "A" }),
            json!({ "type": "organisations.create", "alias": "a" }),
            update(json!({})),
            update(json!({ "name": "" })),
            update(json!({ "alias": "Bad" })),
            update(json!({ "description": "x".repeat(501) })),
            update(json!({ "domain": "a b" })),
            update(json!({ "redirect_url": "http://acme.com" })),
            update(json!({ "sso": true })),
            json!({ "type": "organisations.update", "id": "../../admin", "name": "A" }),
            json!({ "type": "organisations.get" }),
            json!({ "type": "organisations.get", "id": "../../admin" }),
            json!({ "type": "organisations.delete" }),
            json!({ "type": "organisations.delete", "id": APP, "force": true }),
        ];
        for body in bad {
            assert!(
                matches!(
                    parse(&payload(body.clone())),
                    Err(GenesisError::InvalidPayload { .. })
                ),
                "{body}"
            );
        }
    }

    fn email_template_bodies() -> Vec<Value> {
        vec![
            json!({ "type": "email_templates.list", "page": 2, "limit": 50, "search": "wel", "email_type": "magic_link" }),
            json!({ "type": "email_templates.get", "id": APP }),
            json!({ "type": "email_templates.variables", "email_type": "reset_password" }),
            json!({ "type": "email_templates.export", "id": APP, "format": "json" }),
            json!({ "type": "email_templates.export", "id": APP, "format": "mjml" }),
            json!({
                "type": "email_templates.create", "name": "Welcome",
                "email_type": "email_verification", "mjml": "<mjml><mj-body/></mjml>"
            }),
            json!({
                "type": "email_templates.create", "name": "Welcome",
                "email_type": "magic_link", "structure": { "children": [{ "type": "mj-section" }] }
            }),
            json!({ "type": "email_templates.rename", "id": APP, "name": "New" }),
            json!({
                "type": "email_templates.update", "id": APP,
                "structure": { "children": [{ "type": "mj-section" }] }
            }),
            json!({
                "type": "email_templates.update", "id": APP, "name": "New",
                "structure": { "children": [] }
            }),
            json!({ "type": "email_templates.delete", "id": APP }),
        ]
    }

    #[test]
    fn spec_iam_email_templates_2_each_body_round_trips_unchanged() {
        for body in email_template_bodies() {
            let parsed = parse(&payload(body.clone())).expect("valid");
            let stored: Value = serde_json::from_str(&parsed.entry.operation).unwrap();
            assert_eq!(stored, body);
        }
    }

    #[test]
    fn spec_iam_email_templates_2_the_stored_bytes_follow_the_domain_field_order() {
        let list = parse(&payload(json!({ "type": "email_templates.list" }))).expect("valid");
        let full = parse(&payload(json!({
            "type": "email_templates.list", "page": 3, "limit": 5, "search": "w",
            "email_type": "magic_link"
        })))
        .expect("valid");
        let create = parse(&payload(json!({
            "type": "email_templates.create", "name": "N", "email_type": "magic_link",
            "mjml": "<m/>"
        })))
        .expect("valid");
        let structured = parse(&payload(json!({
            "type": "email_templates.create", "name": "N", "email_type": "magic_link",
            "structure": { "children": [] }
        })))
        .expect("valid");

        assert_eq!(
            list.entry.operation,
            r#"{"type":"email_templates.list","page":1,"limit":25}"#
        );
        assert_eq!(
            full.entry.operation,
            concat!(
                r#"{"type":"email_templates.list","page":3,"limit":5,"search":"w","#,
                r#""email_type":"magic_link"}"#
            )
        );
        assert_eq!(
            create.entry.operation,
            r#"{"type":"email_templates.create","name":"N","email_type":"magic_link","mjml":"<m/>"}"#
        );
        assert_eq!(
            structured.entry.operation,
            concat!(
                r#"{"type":"email_templates.create","name":"N","email_type":"magic_link","#,
                r#""structure":{"children":[]}}"#
            )
        );
    }

    #[test]
    fn spec_iam_email_templates_2_an_invalid_body_is_refused() {
        let create = |extra: Value| {
            let mut body = json!({
                "type": "email_templates.create", "name": "N", "email_type": "magic_link"
            });
            for (key, value) in extra.as_object().unwrap() {
                body[key] = value.clone();
            }
            body
        };
        let exact = "a".repeat(MAX_TEMPLATE_BODY);
        assert!(parse(&payload(create(json!({ "mjml": exact })))).is_ok());
        let bad = vec![
            create(json!({})),
            create(json!({ "mjml": "<m/>", "structure": {} })),
            create(json!({ "mjml": "  " })),
            create(json!({ "mjml": "a".repeat(MAX_TEMPLATE_BODY + 1) })),
            create(json!({ "structure": [] })),
            create(json!({ "structure": "x" })),
            create(json!({ "structure": { "k": "a".repeat(MAX_TEMPLATE_BODY) } })),
            create(json!({ "mjml": "<m/>", "name": "" })),
            create(json!({ "mjml": "<m/>", "name": " x " })),
            create(json!({ "mjml": "<m/>", "name": "x".repeat(101) })),
            create(json!({ "mjml": "<m/>", "name": "a\nb" })),
            create(json!({ "mjml": "<m/>", "email_type": "welcome" })),
            create(json!({ "mjml": "<m/>", "tree": [] })),
            json!({ "type": "email_templates.list", "email_type": "welcome" }),
            json!({ "type": "email_templates.list", "order": "asc" }),
            json!({ "type": "email_templates.get" }),
            json!({ "type": "email_templates.get", "id": "../../admin" }),
            json!({ "type": "email_templates.variables" }),
            json!({ "type": "email_templates.variables", "email_type": "welcome" }),
            json!({ "type": "email_templates.export", "id": APP, "format": "html" }),
            json!({ "type": "email_templates.export", "id": APP }),
            json!({ "type": "email_templates.rename", "id": APP }),
            json!({ "type": "email_templates.rename", "id": APP, "name": " " }),
            json!({ "type": "email_templates.rename", "id": "nope", "name": "N" }),
            json!({ "type": "email_templates.update", "id": APP }),
            json!({ "type": "email_templates.update", "id": APP, "structure": [] }),
            json!({ "type": "email_templates.update", "id": APP, "structure": null }),
            json!({ "type": "email_templates.update", "id": APP, "structure": "text" }),
            json!({
                "type": "email_templates.update", "id": APP,
                "structure": { "k": "a".repeat(MAX_TEMPLATE_BODY) }
            }),
            json!({
                "type": "email_templates.update", "id": APP, "name": " ", "structure": {}
            }),
            json!({
                "type": "email_templates.update", "id": "nope", "structure": {}
            }),
            json!({
                "type": "email_templates.update", "id": APP, "structure": {}, "mjml": "<m/>"
            }),
            json!({ "type": "email_templates.delete" }),
            json!({ "type": "email_templates.delete", "id": APP, "force": true }),
        ];
        for body in bad {
            assert!(
                matches!(
                    parse(&payload(body.clone())),
                    Err(GenesisError::InvalidPayload { .. })
                ),
                "{}",
                body.to_string().chars().take(160).collect::<String>()
            );
        }
    }

    const THEME: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a55";

    fn portal_page_bodies() -> Vec<Value> {
        vec![
            json!({ "type": "portal_pages.get", "theme_id": THEME, "page_type": "forgot_password" }),
            json!({
                "type": "portal_pages.put", "theme_id": THEME, "page_type": "login", "tree": []
            }),
            json!({
                "type": "portal_pages.put", "theme_id": THEME, "page_type": "account_chooser",
                "tree": [{ "type": "box", "children": [{ "type": "text" }] }]
            }),
            json!({ "type": "portal_themes.list" }),
            json!({ "type": "portal_themes.get", "theme_id": THEME }),
            json!({ "type": "portal_themes.create", "name": "Noel" }),
            json!({
                "type": "portal_themes.create", "name": "Paques", "copy_of": THEME,
                "tokens": { "colors": { "links": "#112233" } }
            }),
            json!({ "type": "portal_themes.update", "theme_id": THEME, "name": "Noel" }),
            json!({
                "type": "portal_themes.update", "theme_id": THEME,
                "tokens": { "colors": { "links": "#112233" } }, "remove_dark_palette": false
            }),
            json!({
                "type": "portal_themes.update", "theme_id": THEME, "remove_dark_palette": true
            }),
            json!({ "type": "portal_themes.delete", "theme_id": THEME }),
            json!({ "type": "portal_themes.activate", "theme_id": THEME }),
            json!({
                "type": "portal_themes.activate", "theme_id": THEME,
                "fill": { "login": [{ "type": "box" }], "register": [] }
            }),
            json!({ "type": "portal_themes.deactivate" }),
        ]
    }

    #[test]
    fn spec_iam_portal_pages_2_each_body_round_trips_unchanged() {
        for body in portal_page_bodies() {
            let parsed = parse(&payload(body.clone())).expect("valid");
            let stored: Value = serde_json::from_str(&parsed.entry.operation).unwrap();
            assert_eq!(stored, body);
        }
    }

    #[test]
    fn spec_iam_portal_pages_2_an_invalid_body_is_refused() {
        let exact = json!(["a".repeat(MAX_PAGE_TREE - 4)]);
        assert!(
            parse(&payload(json!({
                "type": "portal_pages.put", "theme_id": THEME, "page_type": "login",
                "tree": exact
            })))
            .is_ok()
        );
        let bad = vec![
            json!({ "type": "portal_pages.list" }),
            json!({ "type": "portal_pages.get", "page_type": "login" }),
            json!({ "type": "portal_pages.get", "theme_id": THEME }),
            json!({ "type": "portal_pages.get", "theme_id": "nope", "page_type": "login" }),
            json!({ "type": "portal_pages.get", "theme_id": THEME, "page_type": "nope" }),
            json!({
                "type": "portal_pages.get", "theme_id": THEME, "page_type": "forgotPassword"
            }),
            json!({
                "type": "portal_pages.get", "theme_id": THEME, "page_type": "login",
                "tree": []
            }),
            json!({ "type": "portal_pages.put", "theme_id": THEME, "page_type": "login" }),
            json!({ "type": "portal_pages.put", "page_type": "login", "tree": [] }),
            json!({
                "type": "portal_pages.put", "theme_id": THEME, "page_type": "login",
                "tree": {}
            }),
            json!({
                "type": "portal_pages.put", "theme_id": THEME, "page_type": "login",
                "tree": null
            }),
            json!({
                "type": "portal_pages.put", "theme_id": THEME, "page_type": "nope",
                "tree": []
            }),
            json!({
                "type": "portal_pages.put", "theme_id": THEME, "page_type": "login",
                "tree": ["a".repeat(MAX_PAGE_TREE - 3)]
            }),
            json!({ "type": "portal_themes.list", "theme_id": THEME }),
            json!({ "type": "portal_themes.get" }),
            json!({ "type": "portal_themes.get", "theme_id": "nope" }),
            json!({ "type": "portal_themes.get", "theme_id": THEME, "page_type": "login" }),
            json!({ "type": "portal_themes.create" }),
            json!({ "type": "portal_themes.create", "name": "" }),
            json!({ "type": "portal_themes.create", "name": " Noel" }),
            json!({ "type": "portal_themes.create", "name": "a".repeat(81) }),
            json!({ "type": "portal_themes.create", "name": "N", "tokens": [] }),
            json!({ "type": "portal_themes.create", "name": "N", "copy_of": "nope" }),
            json!({ "type": "portal_themes.update", "theme_id": THEME }),
            json!({ "type": "portal_themes.update", "name": "N" }),
            json!({
                "type": "portal_themes.update", "theme_id": THEME,
                "tokens": { "darkColors": {} }, "remove_dark_palette": true
            }),
            json!({ "type": "portal_themes.delete" }),
            json!({ "type": "portal_themes.delete", "theme_id": THEME, "force": true }),
            json!({ "type": "portal_themes.activate" }),
            json!({
                "type": "portal_themes.activate", "theme_id": THEME,
                "fill": { "nope": [] }
            }),
            json!({
                "type": "portal_themes.activate", "theme_id": THEME,
                "fill": { "login": {} }
            }),
            json!({ "type": "portal_themes.deactivate", "theme_id": THEME }),
        ];
        for body in bad {
            assert!(
                matches!(
                    parse(&payload(body.clone())),
                    Err(GenesisError::InvalidPayload { .. })
                ),
                "{}",
                body.to_string().chars().take(160).collect::<String>()
            );
        }
    }
}
