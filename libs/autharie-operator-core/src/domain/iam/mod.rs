pub mod envelope;
pub mod ports;
pub mod result;
pub mod service;

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

pub const MAX_PAGE_SIZE: u32 = 50;
pub const DEFAULT_PAGE_SIZE: u32 = 25;
pub const MAX_RESULT_BYTES: usize = 512 * 1024;
const MAX_SEARCH_CHARS: usize = 256;
const MAX_EMAIL_CHARS: usize = 254;
const MAX_REALM_NAME_CHARS: usize = 100;
const MAX_DISPLAY_NAME_CHARS: usize = 100;
const MAX_APPLICATION_NAME_CHARS: usize = 100;
const MAX_CLIENT_ID_CHARS: usize = 63;
const MAX_URI_CHARS: usize = 2048;
const MAX_URI_ENTRIES: usize = 10;
const MAX_TOKEN_LIFETIME_SECONDS: i64 = 2_592_000;
const MAX_ROLE_NAME_CHARS: usize = 100;
const MAX_ROLE_DESCRIPTION_CHARS: usize = 500;
const MAX_ORGANISATION_NAME_CHARS: usize = 100;
const MAX_ORGANISATION_ALIAS_CHARS: usize = 63;
const MAX_ORGANISATION_DESCRIPTION_CHARS: usize = 500;
const MAX_ORGANISATION_DOMAIN_CHARS: usize = 253;
const MAX_DOMAIN_LABEL_CHARS: usize = 63;
const MAX_PERMISSIONS: usize = 100;
const MAX_PERMISSION_CHARS: usize = 64;
const MAX_TEMPLATE_NAME_CHARS: usize = 100;
const MAX_TEMPLATE_BODY_BYTES: usize = 256 * 1024;
const MAX_PAGE_TREE_BYTES: usize = 128 * 1024;
const MAX_THEME_NAME_CHARS: usize = 80;
const MAX_THEME_TOKENS_BYTES: usize = 32 * 1024;
const THEME_TOKEN_SECTIONS: [&str; 5] = ["colors", "darkColors", "fonts", "borders", "spacing"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IamError {
    Retry { message: String },
    Rejected { message: String },
}

impl IamError {
    pub fn message(&self) -> &str {
        match self {
            Self::Retry { message } | Self::Rejected { message } => message,
        }
    }

    pub fn is_retry(&self) -> bool {
        matches!(self, Self::Retry { .. })
    }

    pub fn rejected(message: impl Into<String>) -> Self {
        Self::Rejected {
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageSize(u32);

impl PageSize {
    pub fn clamped(requested: u32) -> Self {
        Self(requested.clamp(1, MAX_PAGE_SIZE))
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageNumber(u32);

impl PageNumber {
    pub fn clamped(requested: u32) -> Self {
        Self(requested.max(1))
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct SearchTerm(String);

impl SearchTerm {
    fn parse(raw: &str) -> Result<Option<Self>, IamError> {
        let term = raw.trim();
        if term.is_empty() {
            return Ok(None);
        }
        if term.chars().count() > MAX_SEARCH_CHARS {
            return Err(IamError::rejected("the search term is too long"));
        }
        Ok(Some(Self(term.to_string())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SearchTerm {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SearchTerm(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct AdminEmail(String);

fn valid_email(raw: &str) -> Option<&str> {
    let email = raw.trim();
    let well_formed = email
        .split_once('@')
        .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty());

    (well_formed
        && email.chars().count() <= MAX_EMAIL_CHARS
        && !email.chars().any(|c| c.is_control() || c.is_whitespace()))
    .then_some(email)
}

impl AdminEmail {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        valid_email(raw)
            .map(|email| Self(email.to_string()))
            .ok_or_else(|| IamError::rejected("the admin user needs a valid email"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AdminEmail {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AdminEmail(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct UserEmail(String);

impl UserEmail {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        valid_email(raw)
            .map(|email| Self(email.to_string()))
            .ok_or_else(|| IamError::rejected("the user needs a valid email"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for UserEmail {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("UserEmail(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct RealmName(String);

impl RealmName {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        let valid = !raw.is_empty()
            && raw.chars().count() <= MAX_REALM_NAME_CHARS
            && raw
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));

        if !valid {
            return Err(IamError::rejected("the realm name is not valid"));
        }

        Ok(Self(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for RealmName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RealmName(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct DisplayName(String);

impl DisplayName {
    pub fn parse(raw: &str) -> Result<Option<Self>, IamError> {
        let name = raw.trim();
        if name.is_empty() {
            return Ok(None);
        }
        if name.chars().count() > MAX_DISPLAY_NAME_CHARS || name.chars().any(char::is_control) {
            return Err(IamError::rejected("the display name is not valid"));
        }

        Ok(Some(Self(name.to_string())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for DisplayName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DisplayName(<redacted>)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum ApplicationKind {
    #[serde(rename = "spa")]
    Spa,
    #[serde(rename = "native")]
    Native,
    #[serde(rename = "web")]
    Web,
    #[serde(rename = "m2m")]
    M2m,
}

impl ApplicationKind {
    pub fn is_public(self) -> bool {
        matches!(self, Self::Spa | Self::Native)
    }

    pub fn is_service_account(self) -> bool {
        matches!(self, Self::M2m)
    }

    pub fn is_confidential(self) -> bool {
        !self.is_public()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ApplicationName(String);

impl ApplicationName {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        let name = raw.trim();
        if name.is_empty()
            || name.chars().count() > MAX_APPLICATION_NAME_CHARS
            || name.chars().any(char::is_control)
        {
            return Err(IamError::rejected("the application name is not valid"));
        }

        Ok(Self(name.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApplicationName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ApplicationName(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ClientId(String);

impl ClientId {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        let mut chars = raw.chars();
        let valid = chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            && raw.chars().count() <= MAX_CLIENT_ID_CHARS
            && chars
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'));

        if !valid {
            return Err(IamError::rejected("the client id is not valid"));
        }

        Ok(Self(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ClientId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ClientId(<redacted>)")
    }
}

fn plain(raw: &str) -> bool {
    !raw.is_empty()
        && raw.chars().count() <= MAX_URI_CHARS
        && !raw.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn authority_of(rest: &str) -> Option<&str> {
    let authority = rest.strip_prefix("//")?;
    let end = authority.find(['/', '?']).unwrap_or(authority.len());
    let authority = &authority[..end];
    (!authority.is_empty() && !authority.contains('@')).then_some(authority)
}

fn host_and_port(authority: &str) -> Option<(&str, Option<&str>)> {
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let close = bracketed.find(']')?;
        let after = &bracketed[close + 1..];
        let port = match after {
            "" => None,
            _ => Some(after.strip_prefix(':')?),
        };
        (&authority[..close + 2], port)
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    let port_valid = port.is_none_or(|port| {
        !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) && port.parse::<u16>().is_ok()
    });
    let host_valid = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '[' | ']' | ':'));

    (port_valid && host_valid).then_some((host, port))
}

fn is_loopback(host: &str) -> bool {
    matches!(
        host.to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "[::1]"
    )
}

#[derive(Clone, PartialEq, Eq)]
pub struct RedirectUri {
    value: String,
    custom_scheme: bool,
}

impl RedirectUri {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        let invalid = || IamError::rejected("a redirect URI is not valid");
        if !plain(raw) || raw.contains('#') {
            return Err(invalid());
        }
        let (scheme, rest) = raw.split_once(':').ok_or_else(invalid)?;
        let scheme_valid = scheme
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
        if !scheme_valid || rest.is_empty() {
            return Err(invalid());
        }

        let custom_scheme = match scheme.to_ascii_lowercase().as_str() {
            "https" => {
                authority_of(rest)
                    .and_then(host_and_port)
                    .ok_or_else(invalid)?;
                false
            }
            "http" => {
                let (host, _) = authority_of(rest)
                    .and_then(host_and_port)
                    .ok_or_else(invalid)?;
                if !is_loopback(host) {
                    return Err(invalid());
                }
                false
            }
            "javascript" | "data" | "vbscript" | "file" | "blob" | "about" => {
                return Err(invalid());
            }
            _ => true,
        };

        Ok(Self {
            value: raw.to_string(),
            custom_scheme,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.value
    }

    pub fn is_custom_scheme(&self) -> bool {
        self.custom_scheme
    }
}

impl fmt::Debug for RedirectUri {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RedirectUri(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct WebOrigin(String);

impl WebOrigin {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        let invalid = || IamError::rejected("a web origin is not valid");
        if !plain(raw) {
            return Err(invalid());
        }
        let authority = raw
            .strip_prefix("https://")
            .or_else(|| raw.strip_prefix("http://"))
            .ok_or_else(invalid)?;
        if authority.contains(['/', '?', '#', '@']) {
            return Err(invalid());
        }
        host_and_port(authority).ok_or_else(invalid)?;

        Ok(Self(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for WebOrigin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("WebOrigin(<redacted>)")
    }
}

fn redirects_of(raw: &[String]) -> Result<Vec<RedirectUri>, IamError> {
    if raw.len() > MAX_URI_ENTRIES {
        return Err(IamError::rejected("there are too many redirect URIs"));
    }
    raw.iter().map(|uri| RedirectUri::parse(uri)).collect()
}

fn origins_of(raw: &[String]) -> Result<Vec<WebOrigin>, IamError> {
    if raw.len() > MAX_URI_ENTRIES {
        return Err(IamError::rejected("there are too many web origins"));
    }
    raw.iter().map(|origin| WebOrigin::parse(origin)).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenLifetime(u32);

impl TokenLifetime {
    pub fn parse(seconds: i64) -> Result<Self, IamError> {
        u32::try_from(seconds)
            .ok()
            .filter(|seconds| (1..=MAX_TOKEN_LIFETIME_SECONDS as u32).contains(seconds))
            .map(Self)
            .ok_or_else(|| IamError::rejected("a token lifetime is not valid"))
    }

    pub fn seconds(&self) -> u32 {
        self.0
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct BackchannelLogoutUri(String);

impl BackchannelLogoutUri {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        let uri = RedirectUri::parse(raw)
            .ok()
            .filter(|uri| !uri.is_custom_scheme())
            .ok_or_else(|| IamError::rejected("the backchannel logout URI is not valid"))?;

        Ok(Self(uri.as_str().to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for BackchannelLogoutUri {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("BackchannelLogoutUri(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct RoleName(String);

impl RoleName {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        let name = raw.trim();
        if name.is_empty()
            || name.chars().count() > MAX_ROLE_NAME_CHARS
            || name.chars().any(char::is_control)
        {
            return Err(IamError::rejected("the role name is not valid"));
        }

        Ok(Self(name.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for RoleName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RoleName(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct RoleDescription(String);

impl RoleDescription {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        if raw.chars().count() > MAX_ROLE_DESCRIPTION_CHARS || raw.chars().any(char::is_control) {
            return Err(IamError::rejected("the role description is not valid"));
        }

        Ok(Self(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for RoleDescription {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RoleDescription(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct OrganisationName(String);

impl OrganisationName {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        let name = raw.trim();
        if name.is_empty()
            || name.chars().count() > MAX_ORGANISATION_NAME_CHARS
            || name.chars().any(char::is_control)
        {
            return Err(IamError::rejected("the organisation name is not valid"));
        }

        Ok(Self(name.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for OrganisationName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("OrganisationName(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct OrganisationAlias(String);

impl OrganisationAlias {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        let mut chars = raw.chars();
        let first_ok = chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        let rest_ok = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !first_ok || !rest_ok || raw.len() > MAX_ORGANISATION_ALIAS_CHARS {
            return Err(IamError::rejected("the organisation alias is not valid"));
        }

        Ok(Self(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for OrganisationAlias {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("OrganisationAlias(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct OrganisationDescription(String);

impl OrganisationDescription {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        if raw.chars().count() > MAX_ORGANISATION_DESCRIPTION_CHARS
            || raw.chars().any(char::is_control)
        {
            return Err(IamError::rejected(
                "the organisation description is not valid",
            ));
        }

        Ok(Self(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for OrganisationDescription {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("OrganisationDescription(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct OrganisationDomain(String);

impl OrganisationDomain {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        let domain = raw.to_ascii_lowercase();
        let valid = !domain.is_empty()
            && domain.len() <= MAX_ORGANISATION_DOMAIN_CHARS
            && domain.split('.').all(|label| {
                (1..=MAX_DOMAIN_LABEL_CHARS).contains(&label.len())
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            });
        if !valid {
            return Err(IamError::rejected("the organisation domain is not valid"));
        }

        Ok(Self(domain))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for OrganisationDomain {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("OrganisationDomain(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct RedirectUrl(String);

impl RedirectUrl {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        let url = RedirectUri::parse(raw)
            .ok()
            .filter(|url| !url.is_custom_scheme())
            .ok_or_else(|| IamError::rejected("the organisation redirect URL is not valid"))?;

        Ok(Self(url.as_str().to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for RedirectUrl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RedirectUrl(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Permission(String);

impl Permission {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        let valid = !raw.is_empty()
            && raw.len() <= MAX_PERMISSION_CHARS
            && raw
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'));

        if !valid {
            return Err(IamError::rejected("a permission is not valid"));
        }

        Ok(Self(raw.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Permission {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Permission(<redacted>)")
    }
}

fn permissions_of(raw: &[String]) -> Result<Vec<Permission>, IamError> {
    if raw.len() > MAX_PERMISSIONS {
        return Err(IamError::rejected("there are too many permissions"));
    }
    let mut parsed: Vec<Permission> = Vec::with_capacity(raw.len());
    for permission in raw {
        let permission = Permission::parse(permission)?;
        if !parsed.contains(&permission) {
            parsed.push(permission);
        }
    }

    Ok(parsed)
}

#[derive(Clone, PartialEq, Eq)]
pub struct TemplateName(String);

impl TemplateName {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        let name = raw.trim();
        if name.is_empty()
            || name.chars().count() > MAX_TEMPLATE_NAME_CHARS
            || name.chars().any(char::is_control)
        {
            return Err(IamError::rejected("the template name is not valid"));
        }

        Ok(Self(name.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for TemplateName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TemplateName(<redacted>)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmailType {
    ResetPassword,
    MagicLink,
    EmailVerification,
}

impl EmailType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ResetPassword => "reset_password",
            Self::MagicLink => "magic_link",
            Self::EmailVerification => "email_verification",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Json,
    Mjml,
}

impl ExportFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Mjml => "mjml",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum TemplateBody {
    Mjml(String),
    Structure(Value),
}

impl TemplateBody {
    fn parse(mjml: Option<String>, structure: Option<Value>) -> Result<Self, IamError> {
        let invalid = || IamError::rejected("the template body is not valid");

        match (mjml, structure) {
            (Some(mjml), None) => {
                if mjml.trim().is_empty() || mjml.len() > MAX_TEMPLATE_BODY_BYTES {
                    return Err(invalid());
                }
                Ok(Self::Mjml(mjml))
            }
            (None, Some(structure)) => Ok(Self::Structure(TemplateStructure::parse(structure)?.0)),
            _ => Err(invalid()),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct TemplateStructure(Value);

impl TemplateStructure {
    fn parse(structure: Value) -> Result<Self, IamError> {
        let invalid = || IamError::rejected("the template body is not valid");
        let size = serde_json::to_vec(&structure).map_err(|_| invalid())?.len();
        if !structure.is_object() || size > MAX_TEMPLATE_BODY_BYTES {
            return Err(invalid());
        }
        Ok(Self(structure))
    }

    pub fn as_value(&self) -> &Value {
        &self.0
    }
}

impl fmt::Debug for TemplateStructure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TemplateStructure(<redacted>)")
    }
}

impl fmt::Debug for TemplateBody {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mjml(_) => formatter.write_str("TemplateBody::Mjml(<redacted>)"),
            Self::Structure(_) => formatter.write_str("TemplateBody::Structure(<redacted>)"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortalPageType {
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

impl PortalPageType {
    pub const ALL: [Self; 14] = [
        Self::Login,
        Self::Register,
        Self::Totp,
        Self::ForgotPassword,
        Self::ResetPassword,
        Self::MagicLinkRequest,
        Self::MagicLinkVerify,
        Self::VerifyEmail,
        Self::EmailVerified,
        Self::TotpSetup,
        Self::DeviceVerify,
        Self::DeviceVerified,
        Self::Consent,
        Self::AccountChooser,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Register => "register",
            Self::Totp => "totp",
            Self::ForgotPassword => "forgot_password",
            Self::ResetPassword => "reset_password",
            Self::MagicLinkRequest => "magic_link_request",
            Self::MagicLinkVerify => "magic_link_verify",
            Self::VerifyEmail => "verify_email",
            Self::EmailVerified => "email_verified",
            Self::TotpSetup => "totp_setup",
            Self::DeviceVerify => "device_verify",
            Self::DeviceVerified => "device_verified",
            Self::Consent => "consent",
            Self::AccountChooser => "account_chooser",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, IamError> {
        Self::ALL
            .into_iter()
            .find(|page| page.as_str() == raw)
            .ok_or_else(|| IamError::rejected("the portal page type is not known"))
    }

    pub fn theme_key(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Register => "register",
            Self::Totp => "totp",
            Self::ForgotPassword => "forgotPassword",
            Self::ResetPassword => "resetPassword",
            Self::MagicLinkRequest => "magicLinkRequest",
            Self::MagicLinkVerify => "magicLinkVerify",
            Self::VerifyEmail => "verifyEmail",
            Self::EmailVerified => "emailVerified",
            Self::TotpSetup => "totpSetup",
            Self::DeviceVerify => "deviceVerify",
            Self::DeviceVerified => "deviceVerified",
            Self::Consent => "consent",
            Self::AccountChooser => "accountChooser",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct PageTree(Value);

impl PageTree {
    fn parse(tree: Value) -> Result<Self, IamError> {
        let invalid = || IamError::rejected("the page tree is not valid");
        let size = serde_json::to_vec(&tree).map_err(|_| invalid())?.len();
        if !tree.is_array() || size > MAX_PAGE_TREE_BYTES {
            return Err(invalid());
        }
        Ok(Self(tree))
    }

    pub fn stored(tree: &Value) -> Option<Self> {
        tree.as_array()
            .filter(|nodes| !nodes.is_empty())
            .map(|_| Self(tree.clone()))
    }

    pub fn as_value(&self) -> &Value {
        &self.0
    }
}

impl fmt::Debug for PageTree {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PageTree(<redacted>)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeName(String);

impl ThemeName {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        let name = raw.trim();
        if name.is_empty()
            || name.chars().count() > MAX_THEME_NAME_CHARS
            || name.chars().any(char::is_control)
        {
            return Err(IamError::rejected("the theme name is not valid"));
        }

        Ok(Self(name.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ThemeTokens(Value);

impl ThemeTokens {
    fn parse(tokens: Value) -> Result<Self, IamError> {
        let invalid = || IamError::rejected("the theme tokens are not valid");
        let size = serde_json::to_vec(&tokens).map_err(|_| invalid())?.len();
        let sections_ok = tokens.as_object().is_some_and(|root| {
            root.iter().all(|(key, section)| {
                THEME_TOKEN_SECTIONS.contains(&key.as_str()) && section.is_object()
            })
        });
        if !sections_ok || size > MAX_THEME_TOKENS_BYTES {
            return Err(invalid());
        }

        Ok(Self(tokens))
    }

    pub fn as_value(&self) -> &Value {
        &self.0
    }
}

impl fmt::Debug for ThemeTokens {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ThemeTokens(<redacted>)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting<T> {
    Set(T),
    Clear,
}

#[derive(Clone, PartialEq, Eq)]
pub struct RedirectEntry {
    pub value: RedirectUri,
    pub enabled: bool,
}

impl fmt::Debug for RedirectEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RedirectEntry")
            .field("value", &"<redacted>")
            .field("enabled", &self.enabled)
            .finish()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRedirectEntry {
    value: String,
    #[serde(default = "enabled_by_default")]
    enabled: bool,
}

fn setting_of<T>(
    raw: Option<Option<String>>,
    parse: impl Fn(&str) -> Result<T, IamError>,
) -> Result<Option<Setting<T>>, IamError> {
    raw.map(|text| match text {
        Some(text) => parse(&text).map(Setting::Set),
        None => Ok(Setting::Clear),
    })
    .transpose()
}

fn enabled_by_default() -> bool {
    true
}

fn nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

fn lifetime_of(raw: Option<Option<i64>>) -> Result<Option<Setting<TokenLifetime>>, IamError> {
    raw.map(|raw| match raw {
        Some(seconds) => TokenLifetime::parse(seconds).map(Setting::Set),
        None => Ok(Setting::Clear),
    })
    .transpose()
}

fn entries_of(raw: &[RawRedirectEntry]) -> Result<Vec<RedirectEntry>, IamError> {
    if raw.len() > MAX_URI_ENTRIES {
        return Err(IamError::rejected("there are too many redirect URIs"));
    }
    raw.iter()
        .map(|entry| {
            Ok(RedirectEntry {
                value: RedirectUri::parse(&entry.value)?,
                enabled: entry.enabled,
            })
        })
        .collect()
}

fn create_application(
    name: &str,
    kind: ApplicationKind,
    client_id: &str,
    redirect_uris: &[String],
    web_origins: &[String],
) -> Result<IamOperation, IamError> {
    let redirect_uris = redirects_of(redirect_uris)?;
    let web_origins = origins_of(web_origins)?;
    if kind.is_service_account() {
        if !redirect_uris.is_empty() || !web_origins.is_empty() {
            return Err(IamError::rejected(
                "a machine application takes no redirect URI or web origin",
            ));
        }
    } else if kind != ApplicationKind::Native
        && redirect_uris.iter().any(RedirectUri::is_custom_scheme)
    {
        return Err(IamError::rejected(
            "only a native application takes a custom scheme redirect URI",
        ));
    }

    Ok(IamOperation::ApplicationsCreate {
        name: ApplicationName::parse(name)?,
        kind,
        client_id: ClientId::parse(client_id)?,
        redirect_uris,
        web_origins,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IamOperation {
    ApplicationsList {
        page: PageNumber,
        limit: PageSize,
        search: Option<SearchTerm>,
    },
    ApplicationsGet {
        id: Uuid,
    },
    AdminAccessIssue,
    AdminUserIssue {
        email: AdminEmail,
    },
    RealmsCreate {
        name: RealmName,
        display_name: Option<DisplayName>,
    },
    UsersList {
        page: PageNumber,
        limit: PageSize,
        search: Option<SearchTerm>,
    },
    UsersGet {
        id: Uuid,
    },
    UsersCreate {
        email: UserEmail,
        firstname: Option<DisplayName>,
        lastname: Option<DisplayName>,
    },
    UsersSetEnabled {
        id: Uuid,
        enabled: bool,
    },
    UsersResetPassword {
        id: Uuid,
    },
    UsersUnlock {
        id: Uuid,
    },
    UsersRevokeSessions {
        id: Uuid,
    },
    UsersDelete {
        id: Uuid,
    },
    ApplicationsCreate {
        name: ApplicationName,
        kind: ApplicationKind,
        client_id: ClientId,
        redirect_uris: Vec<RedirectUri>,
        web_origins: Vec<WebOrigin>,
    },
    ApplicationsUpdate {
        id: Uuid,
        name: Option<ApplicationName>,
        enabled: Option<bool>,
        consent_required: Option<bool>,
        require_pkce: Option<bool>,
        direct_access_grants_enabled: Option<bool>,
        oauth_device_code_grant_enabled: Option<bool>,
        access_token_lifetime: Option<Setting<TokenLifetime>>,
        refresh_token_lifetime: Option<Setting<TokenLifetime>>,
        id_token_lifetime: Option<Setting<TokenLifetime>>,
        temporary_token_lifetime: Option<Setting<TokenLifetime>>,
        backchannel_logout_uri: Option<Setting<BackchannelLogoutUri>>,
        backchannel_logout_session_required: Option<bool>,
        redirect_uris: Option<Vec<RedirectEntry>>,
        post_logout_redirect_uris: Option<Vec<RedirectEntry>>,
        web_origins: Option<Vec<WebOrigin>>,
    },
    ApplicationsDelete {
        id: Uuid,
    },
    ApplicationsRevealSecret {
        id: Uuid,
    },
    RolesList {
        page: PageNumber,
        limit: PageSize,
        search: Option<SearchTerm>,
    },
    RolesGet {
        id: Uuid,
    },
    RolesCreate {
        name: RoleName,
        description: Option<RoleDescription>,
        permissions: Vec<Permission>,
    },
    RolesUpdate {
        id: Uuid,
        name: Option<RoleName>,
        description: Option<Setting<RoleDescription>>,
        require_mfa: Option<bool>,
        permissions: Option<Vec<Permission>>,
    },
    RolesDelete {
        id: Uuid,
    },
    OrganisationsList {
        page: PageNumber,
        limit: PageSize,
        search: Option<SearchTerm>,
    },
    OrganisationsGet {
        id: Uuid,
    },
    OrganisationsCreate {
        name: OrganisationName,
        alias: OrganisationAlias,
        description: Option<OrganisationDescription>,
        domain: Option<OrganisationDomain>,
        enabled: bool,
        redirect_url: Option<RedirectUrl>,
    },
    OrganisationsUpdate {
        id: Uuid,
        name: Option<OrganisationName>,
        alias: Option<OrganisationAlias>,
        description: Option<Setting<OrganisationDescription>>,
        domain: Option<Setting<OrganisationDomain>>,
        enabled: Option<bool>,
        redirect_url: Option<Setting<RedirectUrl>>,
    },
    OrganisationsDelete {
        id: Uuid,
    },
    EmailTemplatesList {
        page: PageNumber,
        limit: PageSize,
        search: Option<SearchTerm>,
        email_type: Option<EmailType>,
    },
    EmailTemplatesGet {
        id: Uuid,
    },
    EmailTemplatesVariables {
        email_type: EmailType,
    },
    EmailTemplatesExport {
        id: Uuid,
        format: ExportFormat,
    },
    EmailTemplatesCreate {
        name: TemplateName,
        email_type: EmailType,
        body: TemplateBody,
    },
    EmailTemplatesRename {
        id: Uuid,
        name: TemplateName,
    },
    EmailTemplatesUpdate {
        id: Uuid,
        name: Option<TemplateName>,
        structure: TemplateStructure,
    },
    EmailTemplatesDelete {
        id: Uuid,
    },
    PortalPagesGet {
        theme_id: Uuid,
        page_type: PortalPageType,
    },
    PortalPagesPut {
        theme_id: Uuid,
        page_type: PortalPageType,
        tree: PageTree,
    },
    PortalThemesList,
    PortalThemesGet {
        theme_id: Uuid,
    },
    PortalThemesCreate {
        name: ThemeName,
        tokens: Option<ThemeTokens>,
        copy_of: Option<Uuid>,
    },
    PortalThemesUpdate {
        theme_id: Uuid,
        name: Option<ThemeName>,
        tokens: Option<ThemeTokens>,
        remove_dark_palette: bool,
    },
    PortalThemesDelete {
        theme_id: Uuid,
    },
    PortalThemesActivate {
        theme_id: Uuid,
        fill: Vec<(PortalPageType, PageTree)>,
    },
    PortalThemesDeactivate,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum RawOperation {
    #[serde(rename = "applications.list")]
    List {
        #[serde(default = "first_page")]
        page: u32,
        #[serde(default = "default_page_size")]
        limit: u32,
        #[serde(default)]
        search: Option<String>,
    },
    #[serde(rename = "applications.get")]
    Get { id: Uuid },
    #[serde(rename = "admin_access.issue")]
    AdminAccessIssue,
    #[serde(rename = "admin_user.issue")]
    AdminUserIssue { email: String },
    #[serde(rename = "realms.create")]
    RealmsCreate {
        name: String,
        #[serde(default)]
        display_name: Option<String>,
    },
    #[serde(rename = "users.list")]
    UsersList {
        #[serde(default = "first_page")]
        page: u32,
        #[serde(default = "default_page_size")]
        limit: u32,
        #[serde(default)]
        search: Option<String>,
    },
    #[serde(rename = "users.get")]
    UsersGet { id: Uuid },
    #[serde(rename = "users.create")]
    UsersCreate {
        email: String,
        #[serde(default)]
        firstname: Option<String>,
        #[serde(default)]
        lastname: Option<String>,
    },
    #[serde(rename = "users.set_enabled")]
    UsersSetEnabled { id: Uuid, enabled: bool },
    #[serde(rename = "users.reset_password")]
    UsersResetPassword { id: Uuid },
    #[serde(rename = "users.unlock")]
    UsersUnlock { id: Uuid },
    #[serde(rename = "users.revoke_sessions")]
    UsersRevokeSessions { id: Uuid },
    #[serde(rename = "users.delete")]
    UsersDelete { id: Uuid },
    #[serde(rename = "applications.create")]
    ApplicationsCreate {
        name: String,
        kind: ApplicationKind,
        client_id: String,
        #[serde(default)]
        redirect_uris: Vec<String>,
        #[serde(default)]
        web_origins: Vec<String>,
    },
    #[serde(rename = "applications.update")]
    ApplicationsUpdate {
        id: Uuid,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        enabled: Option<bool>,
        #[serde(default)]
        consent_required: Option<bool>,
        #[serde(default)]
        require_pkce: Option<bool>,
        #[serde(default)]
        direct_access_grants_enabled: Option<bool>,
        #[serde(default)]
        oauth_device_code_grant_enabled: Option<bool>,
        #[serde(default, deserialize_with = "nullable")]
        access_token_lifetime: Option<Option<i64>>,
        #[serde(default, deserialize_with = "nullable")]
        refresh_token_lifetime: Option<Option<i64>>,
        #[serde(default, deserialize_with = "nullable")]
        id_token_lifetime: Option<Option<i64>>,
        #[serde(default, deserialize_with = "nullable")]
        temporary_token_lifetime: Option<Option<i64>>,
        #[serde(default, deserialize_with = "nullable")]
        backchannel_logout_uri: Option<Option<String>>,
        #[serde(default)]
        backchannel_logout_session_required: Option<bool>,
        #[serde(default)]
        redirect_uris: Option<Vec<RawRedirectEntry>>,
        #[serde(default)]
        post_logout_redirect_uris: Option<Vec<RawRedirectEntry>>,
        #[serde(default)]
        web_origins: Option<Vec<String>>,
    },
    #[serde(rename = "applications.delete")]
    ApplicationsDelete { id: Uuid },
    #[serde(rename = "applications.reveal_secret")]
    ApplicationsRevealSecret { id: Uuid },
    #[serde(rename = "roles.list")]
    RolesList {
        #[serde(default = "first_page")]
        page: u32,
        #[serde(default = "default_page_size")]
        limit: u32,
        #[serde(default)]
        search: Option<String>,
    },
    #[serde(rename = "roles.get")]
    RolesGet { id: Uuid },
    #[serde(rename = "roles.create")]
    RolesCreate {
        name: String,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        permissions: Vec<String>,
    },
    #[serde(rename = "roles.update")]
    RolesUpdate {
        id: Uuid,
        #[serde(default)]
        name: Option<String>,
        #[serde(default, deserialize_with = "nullable")]
        description: Option<Option<String>>,
        #[serde(default)]
        require_mfa: Option<bool>,
        #[serde(default)]
        permissions: Option<Vec<String>>,
    },
    #[serde(rename = "roles.delete")]
    RolesDelete { id: Uuid },
    #[serde(rename = "organisations.list")]
    OrganisationsList {
        #[serde(default = "first_page")]
        page: u32,
        #[serde(default = "default_page_size")]
        limit: u32,
        #[serde(default)]
        search: Option<String>,
    },
    #[serde(rename = "organisations.get")]
    OrganisationsGet { id: Uuid },
    #[serde(rename = "organisations.create")]
    OrganisationsCreate {
        name: String,
        alias: String,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        domain: Option<String>,
        #[serde(default = "enabled_by_default")]
        enabled: bool,
        #[serde(default)]
        redirect_url: Option<String>,
    },
    #[serde(rename = "organisations.update")]
    OrganisationsUpdate {
        id: Uuid,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        alias: Option<String>,
        #[serde(default, deserialize_with = "nullable")]
        description: Option<Option<String>>,
        #[serde(default, deserialize_with = "nullable")]
        domain: Option<Option<String>>,
        #[serde(default)]
        enabled: Option<bool>,
        #[serde(default, deserialize_with = "nullable")]
        redirect_url: Option<Option<String>>,
    },
    #[serde(rename = "organisations.delete")]
    OrganisationsDelete { id: Uuid },
    #[serde(rename = "email_templates.list")]
    EmailTemplatesList {
        #[serde(default = "first_page")]
        page: u32,
        #[serde(default = "default_page_size")]
        limit: u32,
        #[serde(default)]
        search: Option<String>,
        #[serde(default)]
        email_type: Option<EmailType>,
    },
    #[serde(rename = "email_templates.get")]
    EmailTemplatesGet { id: Uuid },
    #[serde(rename = "email_templates.variables")]
    EmailTemplatesVariables { email_type: EmailType },
    #[serde(rename = "email_templates.export")]
    EmailTemplatesExport { id: Uuid, format: ExportFormat },
    #[serde(rename = "email_templates.create")]
    EmailTemplatesCreate {
        name: String,
        email_type: EmailType,
        #[serde(default)]
        mjml: Option<String>,
        #[serde(default)]
        structure: Option<Value>,
    },
    #[serde(rename = "email_templates.rename")]
    EmailTemplatesRename { id: Uuid, name: String },
    #[serde(rename = "email_templates.update")]
    EmailTemplatesUpdate {
        id: Uuid,
        #[serde(default)]
        name: Option<String>,
        structure: Value,
    },
    #[serde(rename = "email_templates.delete")]
    EmailTemplatesDelete { id: Uuid },
    #[serde(rename = "portal_pages.get")]
    PortalPagesGet {
        theme_id: Uuid,
        page_type: PortalPageType,
    },
    #[serde(rename = "portal_pages.put")]
    PortalPagesPut {
        theme_id: Uuid,
        page_type: PortalPageType,
        tree: Value,
    },
    #[serde(rename = "portal_themes.list")]
    PortalThemesList,
    #[serde(rename = "portal_themes.get")]
    PortalThemesGet { theme_id: Uuid },
    #[serde(rename = "portal_themes.create")]
    PortalThemesCreate {
        name: String,
        #[serde(default)]
        tokens: Option<Value>,
        #[serde(default)]
        copy_of: Option<Uuid>,
    },
    #[serde(rename = "portal_themes.update")]
    PortalThemesUpdate {
        theme_id: Uuid,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        tokens: Option<Value>,
        #[serde(default)]
        remove_dark_palette: Option<bool>,
    },
    #[serde(rename = "portal_themes.delete")]
    PortalThemesDelete { theme_id: Uuid },
    #[serde(rename = "portal_themes.activate")]
    PortalThemesActivate {
        theme_id: Uuid,
        #[serde(default)]
        fill: Option<BTreeMap<String, Value>>,
    },
    #[serde(rename = "portal_themes.deactivate")]
    PortalThemesDeactivate,
}

impl IamOperation {
    fn changes_nothing(&self) -> bool {
        match self {
            Self::ApplicationsUpdate {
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
            } => {
                name.is_none()
                    && enabled.is_none()
                    && consent_required.is_none()
                    && require_pkce.is_none()
                    && direct_access_grants_enabled.is_none()
                    && oauth_device_code_grant_enabled.is_none()
                    && access_token_lifetime.is_none()
                    && refresh_token_lifetime.is_none()
                    && id_token_lifetime.is_none()
                    && temporary_token_lifetime.is_none()
                    && backchannel_logout_uri.is_none()
                    && backchannel_logout_session_required.is_none()
                    && redirect_uris.is_none()
                    && post_logout_redirect_uris.is_none()
                    && web_origins.is_none()
            }
            Self::RolesUpdate {
                name,
                description,
                require_mfa,
                permissions,
                ..
            } => {
                name.is_none()
                    && description.is_none()
                    && require_mfa.is_none()
                    && permissions.is_none()
            }
            Self::OrganisationsUpdate {
                name,
                alias,
                description,
                domain,
                enabled,
                redirect_url,
                ..
            } => {
                name.is_none()
                    && alias.is_none()
                    && description.is_none()
                    && domain.is_none()
                    && enabled.is_none()
                    && redirect_url.is_none()
            }
            _ => false,
        }
    }
}

fn first_page() -> u32 {
    1
}

fn default_page_size() -> u32 {
    DEFAULT_PAGE_SIZE
}

impl FromStr for IamOperation {
    type Err = IamError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let parsed: RawOperation = serde_json::from_str(raw).map_err(|_| {
            IamError::rejected("the request names an operation that does not exist")
        })?;

        Ok(match parsed {
            RawOperation::List {
                page,
                limit,
                search,
            } => Self::ApplicationsList {
                page: PageNumber::clamped(page),
                limit: PageSize::clamped(limit),
                search: search
                    .as_deref()
                    .map(SearchTerm::parse)
                    .transpose()?
                    .flatten(),
            },
            RawOperation::Get { id } => Self::ApplicationsGet { id },
            RawOperation::AdminAccessIssue => Self::AdminAccessIssue,
            RawOperation::AdminUserIssue { email } => Self::AdminUserIssue {
                email: AdminEmail::parse(&email)?,
            },
            RawOperation::RealmsCreate { name, display_name } => Self::RealmsCreate {
                name: RealmName::parse(&name)?,
                display_name: display_name
                    .as_deref()
                    .map(DisplayName::parse)
                    .transpose()?
                    .flatten(),
            },
            RawOperation::UsersList {
                page,
                limit,
                search,
            } => Self::UsersList {
                page: PageNumber::clamped(page),
                limit: PageSize::clamped(limit),
                search: search
                    .as_deref()
                    .map(SearchTerm::parse)
                    .transpose()?
                    .flatten(),
            },
            RawOperation::UsersGet { id } => Self::UsersGet { id },
            RawOperation::UsersCreate {
                email,
                firstname,
                lastname,
            } => Self::UsersCreate {
                email: UserEmail::parse(&email)?,
                firstname: firstname
                    .as_deref()
                    .map(DisplayName::parse)
                    .transpose()?
                    .flatten(),
                lastname: lastname
                    .as_deref()
                    .map(DisplayName::parse)
                    .transpose()?
                    .flatten(),
            },
            RawOperation::UsersSetEnabled { id, enabled } => Self::UsersSetEnabled { id, enabled },
            RawOperation::UsersResetPassword { id } => Self::UsersResetPassword { id },
            RawOperation::UsersUnlock { id } => Self::UsersUnlock { id },
            RawOperation::UsersRevokeSessions { id } => Self::UsersRevokeSessions { id },
            RawOperation::UsersDelete { id } => Self::UsersDelete { id },
            RawOperation::ApplicationsCreate {
                name,
                kind,
                client_id,
                redirect_uris,
                web_origins,
            } => create_application(&name, kind, &client_id, &redirect_uris, &web_origins)?,
            RawOperation::ApplicationsUpdate {
                id,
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
            } => {
                let update = Self::ApplicationsUpdate {
                    id,
                    name: name.as_deref().map(ApplicationName::parse).transpose()?,
                    enabled,
                    consent_required,
                    require_pkce,
                    direct_access_grants_enabled,
                    oauth_device_code_grant_enabled,
                    access_token_lifetime: lifetime_of(access_token_lifetime)?,
                    refresh_token_lifetime: lifetime_of(refresh_token_lifetime)?,
                    id_token_lifetime: lifetime_of(id_token_lifetime)?,
                    temporary_token_lifetime: lifetime_of(temporary_token_lifetime)?,
                    backchannel_logout_uri: backchannel_logout_uri
                        .map(|uri| match uri {
                            Some(uri) => BackchannelLogoutUri::parse(&uri).map(Setting::Set),
                            None => Ok(Setting::Clear),
                        })
                        .transpose()?,
                    backchannel_logout_session_required,
                    redirect_uris: redirect_uris.as_deref().map(entries_of).transpose()?,
                    post_logout_redirect_uris: post_logout_redirect_uris
                        .as_deref()
                        .map(entries_of)
                        .transpose()?,
                    web_origins: web_origins.as_deref().map(origins_of).transpose()?,
                };
                if update.changes_nothing() {
                    return Err(IamError::rejected("the update changes nothing"));
                }
                update
            }
            RawOperation::ApplicationsDelete { id } => Self::ApplicationsDelete { id },
            RawOperation::ApplicationsRevealSecret { id } => Self::ApplicationsRevealSecret { id },
            RawOperation::RolesList {
                page,
                limit,
                search,
            } => Self::RolesList {
                page: PageNumber::clamped(page),
                limit: PageSize::clamped(limit),
                search: search
                    .as_deref()
                    .map(SearchTerm::parse)
                    .transpose()?
                    .flatten(),
            },
            RawOperation::RolesGet { id } => Self::RolesGet { id },
            RawOperation::RolesCreate {
                name,
                description,
                permissions,
            } => Self::RolesCreate {
                name: RoleName::parse(&name)?,
                description: description
                    .as_deref()
                    .map(RoleDescription::parse)
                    .transpose()?,
                permissions: permissions_of(&permissions)?,
            },
            RawOperation::RolesUpdate {
                id,
                name,
                description,
                require_mfa,
                permissions,
            } => {
                let update = Self::RolesUpdate {
                    id,
                    name: name.as_deref().map(RoleName::parse).transpose()?,
                    description: description
                        .map(|text| match text {
                            Some(text) => RoleDescription::parse(&text).map(Setting::Set),
                            None => Ok(Setting::Clear),
                        })
                        .transpose()?,
                    require_mfa,
                    permissions: permissions.as_deref().map(permissions_of).transpose()?,
                };
                if update.changes_nothing() {
                    return Err(IamError::rejected("the update changes nothing"));
                }
                update
            }
            RawOperation::RolesDelete { id } => Self::RolesDelete { id },
            RawOperation::OrganisationsList {
                page,
                limit,
                search,
            } => Self::OrganisationsList {
                page: PageNumber::clamped(page),
                limit: PageSize::clamped(limit),
                search: search
                    .as_deref()
                    .map(SearchTerm::parse)
                    .transpose()?
                    .flatten(),
            },
            RawOperation::OrganisationsGet { id } => Self::OrganisationsGet { id },
            RawOperation::OrganisationsCreate {
                name,
                alias,
                description,
                domain,
                enabled,
                redirect_url,
            } => Self::OrganisationsCreate {
                name: OrganisationName::parse(&name)?,
                alias: OrganisationAlias::parse(&alias)?,
                description: description
                    .as_deref()
                    .map(OrganisationDescription::parse)
                    .transpose()?,
                domain: domain
                    .as_deref()
                    .map(OrganisationDomain::parse)
                    .transpose()?,
                enabled,
                redirect_url: redirect_url
                    .as_deref()
                    .map(RedirectUrl::parse)
                    .transpose()?,
            },
            RawOperation::OrganisationsUpdate {
                id,
                name,
                alias,
                description,
                domain,
                enabled,
                redirect_url,
            } => {
                let update = Self::OrganisationsUpdate {
                    id,
                    name: name.as_deref().map(OrganisationName::parse).transpose()?,
                    alias: alias.as_deref().map(OrganisationAlias::parse).transpose()?,
                    description: setting_of(description, OrganisationDescription::parse)?,
                    domain: setting_of(domain, OrganisationDomain::parse)?,
                    enabled,
                    redirect_url: setting_of(redirect_url, RedirectUrl::parse)?,
                };
                if update.changes_nothing() {
                    return Err(IamError::rejected("the update changes nothing"));
                }
                update
            }
            RawOperation::OrganisationsDelete { id } => Self::OrganisationsDelete { id },
            RawOperation::EmailTemplatesList {
                page,
                limit,
                search,
                email_type,
            } => Self::EmailTemplatesList {
                page: PageNumber::clamped(page),
                limit: PageSize::clamped(limit),
                search: search
                    .as_deref()
                    .map(SearchTerm::parse)
                    .transpose()?
                    .flatten(),
                email_type,
            },
            RawOperation::EmailTemplatesGet { id } => Self::EmailTemplatesGet { id },
            RawOperation::EmailTemplatesVariables { email_type } => {
                Self::EmailTemplatesVariables { email_type }
            }
            RawOperation::EmailTemplatesExport { id, format } => {
                Self::EmailTemplatesExport { id, format }
            }
            RawOperation::EmailTemplatesCreate {
                name,
                email_type,
                mjml,
                structure,
            } => Self::EmailTemplatesCreate {
                name: TemplateName::parse(&name)?,
                email_type,
                body: TemplateBody::parse(mjml, structure)?,
            },
            RawOperation::EmailTemplatesRename { id, name } => Self::EmailTemplatesRename {
                id,
                name: TemplateName::parse(&name)?,
            },
            RawOperation::EmailTemplatesUpdate {
                id,
                name,
                structure,
            } => Self::EmailTemplatesUpdate {
                id,
                name: name.as_deref().map(TemplateName::parse).transpose()?,
                structure: TemplateStructure::parse(structure)?,
            },
            RawOperation::EmailTemplatesDelete { id } => Self::EmailTemplatesDelete { id },
            RawOperation::PortalPagesGet {
                theme_id,
                page_type,
            } => Self::PortalPagesGet {
                theme_id,
                page_type,
            },
            RawOperation::PortalPagesPut {
                theme_id,
                page_type,
                tree,
            } => Self::PortalPagesPut {
                theme_id,
                page_type,
                tree: PageTree::parse(tree)?,
            },
            RawOperation::PortalThemesList => Self::PortalThemesList,
            RawOperation::PortalThemesGet { theme_id } => Self::PortalThemesGet { theme_id },
            RawOperation::PortalThemesCreate {
                name,
                tokens,
                copy_of,
            } => Self::PortalThemesCreate {
                name: ThemeName::parse(&name)?,
                tokens: tokens.map(ThemeTokens::parse).transpose()?,
                copy_of,
            },
            RawOperation::PortalThemesUpdate {
                theme_id,
                name,
                tokens,
                remove_dark_palette,
            } => {
                if name.is_none() && tokens.is_none() && remove_dark_palette.is_none() {
                    return Err(IamError::rejected("the update changes nothing"));
                }
                let remove_dark_palette = remove_dark_palette.unwrap_or(false);
                let tokens = tokens.map(ThemeTokens::parse).transpose()?;
                if remove_dark_palette
                    && tokens
                        .as_ref()
                        .is_some_and(|tokens| tokens.as_value().get("darkColors").is_some())
                {
                    return Err(IamError::rejected(
                        "the dark palette cannot be removed and set in the same update",
                    ));
                }
                Self::PortalThemesUpdate {
                    theme_id,
                    name: name.as_deref().map(ThemeName::parse).transpose()?,
                    tokens,
                    remove_dark_palette,
                }
            }
            RawOperation::PortalThemesDelete { theme_id } => Self::PortalThemesDelete { theme_id },
            RawOperation::PortalThemesActivate { theme_id, fill } => Self::PortalThemesActivate {
                theme_id,
                fill: fill
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(page_type, tree)| {
                        Ok((PortalPageType::parse(&page_type)?, PageTree::parse(tree)?))
                    })
                    .collect::<Result<_, IamError>>()?,
            },
            RawOperation::PortalThemesDeactivate => Self::PortalThemesDeactivate,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestId(Uuid);

impl RequestId {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        Uuid::parse_str(raw)
            .map(Self)
            .map_err(|_| IamError::rejected("the request id is not a UUID"))
    }
}

impl fmt::Display for RequestId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0.hyphenated())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const ID: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a11";

    fn list(page: u32, limit: u32) -> IamOperation {
        IamOperation::from_str(
            format!(r#"{{"type":"applications.list","page":{page},"limit":{limit}}}"#).as_str(),
        )
        .expect("parsed")
    }

    #[test]
    fn a_list_without_page_or_limit_takes_the_defaults() {
        let operation = IamOperation::from_str(r#"{"type":"applications.list"}"#).unwrap();

        assert_eq!(
            operation,
            IamOperation::ApplicationsList {
                page: PageNumber::clamped(1),
                limit: PageSize::clamped(DEFAULT_PAGE_SIZE),
                search: None,
            }
        );
    }

    #[test]
    fn a_limit_above_fifty_is_clamped_to_fifty() {
        for requested in [51, 100, 10_000, u32::MAX] {
            let IamOperation::ApplicationsList { limit, .. } = list(1, requested) else {
                panic!("a list");
            };
            assert_eq!(limit.get(), MAX_PAGE_SIZE, "{requested}");
        }
    }

    #[test]
    fn a_limit_of_zero_and_a_page_of_zero_are_raised_to_one() {
        let IamOperation::ApplicationsList { page, limit, .. } = list(0, 0) else {
            panic!("a list");
        };

        assert_eq!(page.get(), 1);
        assert_eq!(limit.get(), 1);
    }

    #[test]
    fn a_limit_within_bounds_is_kept() {
        let IamOperation::ApplicationsList { limit, .. } = list(3, 50) else {
            panic!("a list");
        };

        assert_eq!(limit.get(), 50);
    }

    #[test]
    fn a_search_term_is_trimmed_and_a_blank_one_is_no_search() {
        let kept = IamOperation::from_str(r#"{"type":"applications.list","search":"  web  "}"#);
        let blank = IamOperation::from_str(r#"{"type":"applications.list","search":"   "}"#);

        let Ok(IamOperation::ApplicationsList { search, .. }) = kept else {
            panic!("a list");
        };
        assert_eq!(search.as_ref().map(SearchTerm::as_str), Some("web"));
        let Ok(IamOperation::ApplicationsList { search, .. }) = blank else {
            panic!("a list");
        };
        assert_eq!(search, None);
    }

    #[test]
    fn a_search_term_never_reaches_a_log_line() {
        let operation =
            IamOperation::from_str(r#"{"type":"applications.list","search":"jane.doe"}"#).unwrap();

        assert!(!format!("{operation:?}").contains("jane.doe"));
    }

    #[test]
    fn a_search_term_over_the_cap_is_refused() {
        let raw = format!(
            r#"{{"type":"applications.list","search":"{}"}}"#,
            "a".repeat(MAX_SEARCH_CHARS + 1)
        );

        assert!(matches!(
            IamOperation::from_str(raw.as_str()),
            Err(IamError::Rejected { .. })
        ));
    }

    #[test]
    fn a_get_carries_the_application_uuid() {
        let operation = IamOperation::from_str(
            format!(r#"{{"type":"applications.get","id":"{ID}"}}"#).as_str(),
        )
        .unwrap();

        assert_eq!(
            operation,
            IamOperation::ApplicationsGet {
                id: Uuid::parse_str(ID).unwrap()
            }
        );
    }

    #[test]
    fn issuing_admin_access_takes_no_parameters() {
        assert_eq!(
            IamOperation::from_str(r#"{"type":"admin_access.issue"}"#).unwrap(),
            IamOperation::AdminAccessIssue
        );
    }

    #[test]
    fn issuing_an_admin_user_carries_a_valid_email() {
        assert_eq!(
            IamOperation::from_str(r#"{"type":"admin_user.issue","email":"alice@acme.test"}"#)
                .unwrap(),
            IamOperation::AdminUserIssue {
                email: AdminEmail::parse("alice@acme.test").unwrap()
            }
        );
        for raw in [
            r#"{"type":"admin_user.issue"}"#,
            r#"{"type":"admin_user.issue","email":"no-at-sign"}"#,
            r#"{"type":"admin_user.issue","email":"a b@acme.test"}"#,
            r#"{"type":"admin_user.issue","email":"@acme.test"}"#,
        ] {
            assert!(IamOperation::from_str(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn spec_realms_create_r7_the_operator_reads_the_name_and_the_display_name() {
        assert_eq!(
            IamOperation::from_str(
                r#"{"type":"realms.create","name":"partners","display_name":" Acme "}"#
            )
            .unwrap(),
            IamOperation::RealmsCreate {
                name: RealmName::parse("partners").unwrap(),
                display_name: DisplayName::parse("Acme").unwrap(),
            }
        );
        assert!(matches!(
            IamOperation::from_str(r#"{"type":"realms.create","name":"p","display_name":" "}"#),
            Ok(IamOperation::RealmsCreate {
                display_name: None,
                ..
            })
        ));
        for raw in [
            r#"{"type":"realms.create"}"#,
            r#"{"type":"realms.create","name":""}"#,
            r#"{"type":"realms.create","name":"a/b"}"#,
            r#"{"type":"realms.create","name":"../master"}"#,
            r#"{"type":"realms.create","name":"p","display_name":"a\nb"}"#,
        ] {
            assert!(IamOperation::from_str(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn a_realm_name_and_a_display_name_never_reach_a_log_line() {
        let operation = IamOperation::from_str(
            r#"{"type":"realms.create","name":"partners","display_name":"Acme Santé"}"#,
        )
        .unwrap();

        let shown = format!("{operation:?}");
        assert!(!shown.contains("partners"));
        assert!(!shown.contains("Acme"));
    }

    #[test]
    fn an_admin_email_never_reaches_a_log_line() {
        let email = AdminEmail::parse("alice@acme.test").unwrap();

        assert!(!format!("{email:?}").contains("alice"));
    }

    #[test]
    fn only_the_named_operations_exist() {
        for raw in [
            r#"{"type":"applications.remove","id":"x"}"#,
            r#"{"type":"users.purge"}"#,
            r#"{"type":"applications.get","id":"../../admin"}"#,
            r#"{"type":"applications.get"}"#,
            r#"{"path":"/realms/master/clients"}"#,
            "not json",
            "",
        ] {
            assert!(
                matches!(IamOperation::from_str(raw), Err(IamError::Rejected { .. })),
                "{raw}"
            );
        }
    }

    fn user(kind: &str) -> IamOperation {
        IamOperation::from_str(format!(r#"{{"type":"users.{kind}","id":"{ID}"}}"#).as_str())
            .expect("parsed")
    }

    #[test]
    fn the_eight_user_operations_parse() {
        let id = Uuid::parse_str(ID).unwrap();

        assert_eq!(
            IamOperation::from_str(r#"{"type":"users.list"}"#).unwrap(),
            IamOperation::UsersList {
                page: PageNumber::clamped(1),
                limit: PageSize::clamped(DEFAULT_PAGE_SIZE),
                search: None,
            }
        );
        assert_eq!(user("get"), IamOperation::UsersGet { id });
        assert_eq!(
            IamOperation::from_str(
                r#"{"type":"users.create","email":" a@b.test ","firstname":" Ann ","lastname":" "}"#
            )
            .unwrap(),
            IamOperation::UsersCreate {
                email: UserEmail::parse("a@b.test").unwrap(),
                firstname: DisplayName::parse("Ann").unwrap(),
                lastname: None,
            }
        );
        assert_eq!(
            IamOperation::from_str(
                format!(r#"{{"type":"users.set_enabled","id":"{ID}","enabled":false}}"#).as_str()
            )
            .unwrap(),
            IamOperation::UsersSetEnabled { id, enabled: false }
        );
        assert_eq!(
            user("reset_password"),
            IamOperation::UsersResetPassword { id }
        );
        assert_eq!(user("unlock"), IamOperation::UsersUnlock { id });
        assert_eq!(
            user("revoke_sessions"),
            IamOperation::UsersRevokeSessions { id }
        );
        assert_eq!(user("delete"), IamOperation::UsersDelete { id });
    }

    #[test]
    fn a_user_list_is_clamped_and_a_bad_user_body_is_refused() {
        let IamOperation::UsersList { page, limit, .. } =
            IamOperation::from_str(r#"{"type":"users.list","page":0,"limit":900,"search":" jo "}"#)
                .unwrap()
        else {
            panic!("a list");
        };
        assert_eq!((page.get(), limit.get()), (1, MAX_PAGE_SIZE));
        for raw in [
            r#"{"type":"users.get","id":"../x"}"#,
            r#"{"type":"users.get"}"#,
            r#"{"type":"users.create"}"#,
            r#"{"type":"users.create","email":"nope"}"#,
            r#"{"type":"users.create","email":"a@b.test","firstname":"a\nb"}"#,
            r#"{"type":"users.set_enabled","id":"0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a11"}"#,
        ] {
            assert!(IamOperation::from_str(raw).is_err(), "{raw}");
        }
        let long = format!(
            r#"{{"type":"users.create","email":"a@b.test","lastname":"{}"}}"#,
            "x".repeat(MAX_DISPLAY_NAME_CHARS + 1)
        );
        assert!(IamOperation::from_str(long.as_str()).is_err());
    }

    #[test]
    fn a_user_email_and_names_never_reach_a_log_line() {
        let operation = IamOperation::from_str(
            r#"{"type":"users.create","email":"alice@acme.test","firstname":"Alice","lastname":"Martin"}"#,
        )
        .unwrap();

        let shown = format!("{operation:?}");
        for secret in ["alice", "Alice", "Martin"] {
            assert!(!shown.contains(secret), "{shown}");
        }
    }

    fn app(body: Value) -> Result<IamOperation, IamError> {
        IamOperation::from_str(body.to_string().as_str())
    }

    #[test]
    fn spec_iam_applications_2_the_three_operations_parse_in_their_newtypes() {
        let id = Uuid::parse_str(ID).unwrap();

        assert_eq!(
            app(json!({
                "type": "applications.create",
                "name": " Billing ",
                "kind": "native",
                "client_id": "billing-1",
                "redirect_uris": ["com.acme.app:/cb", "http://localhost:3000/cb"],
                "web_origins": ["https://app.acme.test"]
            }))
            .unwrap(),
            IamOperation::ApplicationsCreate {
                name: ApplicationName::parse("Billing").unwrap(),
                kind: ApplicationKind::Native,
                client_id: ClientId::parse("billing-1").unwrap(),
                redirect_uris: vec![
                    RedirectUri::parse("com.acme.app:/cb").unwrap(),
                    RedirectUri::parse("http://localhost:3000/cb").unwrap()
                ],
                web_origins: vec![WebOrigin::parse("https://app.acme.test").unwrap()],
            }
        );
        assert_eq!(
            app(json!({
                "type": "applications.update",
                "id": ID,
                "enabled": false,
                "redirect_uris": []
            }))
            .unwrap(),
            IamOperation::ApplicationsUpdate {
                id,
                name: None,
                enabled: Some(false),
                consent_required: None,
                require_pkce: None,
                direct_access_grants_enabled: None,
                oauth_device_code_grant_enabled: None,
                access_token_lifetime: None,
                refresh_token_lifetime: None,
                id_token_lifetime: None,
                temporary_token_lifetime: None,
                backchannel_logout_uri: None,
                backchannel_logout_session_required: None,
                redirect_uris: Some(Vec::new()),
                post_logout_redirect_uris: None,
                web_origins: None,
            }
        );
        assert_eq!(
            app(json!({ "type": "applications.delete", "id": ID })).unwrap(),
            IamOperation::ApplicationsDelete { id }
        );
    }

    #[test]
    fn spec_iam_applications_1_a_bad_application_body_is_refused() {
        let create = |kind: &str, extra: Value| {
            let mut body = json!({
                "type": "applications.create",
                "name": "Billing",
                "kind": kind,
                "client_id": "billing"
            });
            for (key, value) in extra.as_object().unwrap() {
                body[key] = value.clone();
            }
            app(body)
        };
        let many = vec!["https://a.test/cb"; MAX_URI_ENTRIES + 1];

        for refused in [
            create("mcp", json!({ "redirect_uris": ["https://a.test/cb"] })),
            create("m2m", json!({ "redirect_uris": ["https://a.test/cb"] })),
            create("m2m", json!({ "web_origins": ["https://a.test"] })),
            create("spa", json!({ "redirect_uris": ["com.acme:/cb"] })),
            create("web", json!({ "redirect_uris": ["com.acme:/cb"] })),
            create("spa", json!({ "redirect_uris": ["https://a.test/cb#x"] })),
            create("spa", json!({ "redirect_uris": ["http://a.test/cb"] })),
            create("spa", json!({ "redirect_uris": ["javascript:alert(1)"] })),
            create("spa", json!({ "redirect_uris": ["/relative"] })),
            create("spa", json!({ "redirect_uris": many })),
            create(
                "spa",
                json!({ "redirect_uris": ["https://a.test/cb"], "web_origins": ["https://a.test/"] }),
            ),
            create(
                "spa",
                json!({ "redirect_uris": ["https://a.test/cb"], "web_origins": ["ftp://a.test"] }),
            ),
            create(
                "spa",
                json!({ "redirect_uris": ["https://a.test/cb"], "web_origins": ["https://a.test:99999"] }),
            ),
            create(
                "spa",
                json!({ "redirect_uris": ["https://a.test/cb"], "client_id": "Bad Id" }),
            ),
            create(
                "spa",
                json!({ "redirect_uris": ["https://a.test/cb"], "client_id": "-x" }),
            ),
            create(
                "spa",
                json!({ "redirect_uris": ["https://a.test/cb"], "name": " " }),
            ),
            create(
                "spa",
                json!({ "redirect_uris": ["https://a.test/cb"], "name": "a".repeat(101) }),
            ),
            create(
                "spa",
                json!({ "redirect_uris": ["https://a.test/cb"], "name": "a\nb" }),
            ),
            app(json!({ "type": "applications.update", "id": ID })),
            app(json!({ "type": "applications.update", "id": "../x", "enabled": true })),
            app(json!({ "type": "applications.delete", "id": "nope" })),
        ] {
            assert!(
                matches!(refused, Err(IamError::Rejected { .. })),
                "{refused:?}"
            );
        }
        assert!(create("m2m", json!({ "redirect_uris": [], "web_origins": [] })).is_ok());
        for kind in ["spa", "native", "web"] {
            assert!(create(kind, json!({})).is_ok(), "{kind}");
            assert!(
                create(kind, json!({ "redirect_uris": [] })).is_ok(),
                "{kind}"
            );
        }
        assert!(
            create(
                "web",
                json!({ "redirect_uris": ["https://a.test/cb", "http://127.0.0.1:8080/cb", "http://[::1]/cb"], "web_origins": ["http://localhost:3000"] })
            )
            .is_ok()
        );
    }

    #[test]
    fn spec_iam_applications_8_an_application_body_never_reaches_a_log_line() {
        let operation = app(json!({
            "type": "applications.create",
            "name": "Payroll Secret",
            "kind": "web",
            "client_id": "payroll-x",
            "redirect_uris": ["https://payroll.acme.test/cb"],
            "web_origins": ["https://payroll.acme.test"]
        }))
        .unwrap();

        let shown = format!("{operation:?}");
        for secret in ["Payroll", "payroll"] {
            assert!(!shown.contains(secret), "{shown}");
        }
    }

    #[test]
    fn spec_iam_application_detail_3_the_extended_update_parses_in_its_newtypes() {
        let id = Uuid::parse_str(ID).unwrap();

        assert_eq!(
            app(json!({
                "type": "applications.update",
                "id": ID,
                "consent_required": true,
                "require_pkce": false,
                "direct_access_grants_enabled": true,
                "oauth_device_code_grant_enabled": false,
                "access_token_lifetime": 300,
                "refresh_token_lifetime": null,
                "id_token_lifetime": 60,
                "temporary_token_lifetime": 2592000,
                "backchannel_logout_uri": "https://a.test/logout",
                "backchannel_logout_session_required": true,
                "redirect_uris": [{ "value": "https://a.test/cb", "enabled": false }],
                "post_logout_redirect_uris": [{ "value": "https://a.test/bye", "enabled": true }],
                "web_origins": ["https://a.test"]
            }))
            .unwrap(),
            IamOperation::ApplicationsUpdate {
                id,
                name: None,
                enabled: None,
                consent_required: Some(true),
                require_pkce: Some(false),
                direct_access_grants_enabled: Some(true),
                oauth_device_code_grant_enabled: Some(false),
                access_token_lifetime: Some(Setting::Set(TokenLifetime::parse(300).unwrap())),
                refresh_token_lifetime: Some(Setting::Clear),
                id_token_lifetime: Some(Setting::Set(TokenLifetime::parse(60).unwrap())),
                temporary_token_lifetime: Some(Setting::Set(
                    TokenLifetime::parse(2_592_000).unwrap()
                )),
                backchannel_logout_uri: Some(Setting::Set(
                    BackchannelLogoutUri::parse("https://a.test/logout").unwrap()
                )),
                backchannel_logout_session_required: Some(true),
                redirect_uris: Some(vec![RedirectEntry {
                    value: RedirectUri::parse("https://a.test/cb").unwrap(),
                    enabled: false,
                }]),
                post_logout_redirect_uris: Some(vec![RedirectEntry {
                    value: RedirectUri::parse("https://a.test/bye").unwrap(),
                    enabled: true,
                }]),
                web_origins: Some(vec![WebOrigin::parse("https://a.test").unwrap()]),
            }
        );
        assert!(matches!(
            app(json!({ "type": "applications.update", "id": ID, "backchannel_logout_uri": null }))
                .unwrap(),
            IamOperation::ApplicationsUpdate {
                backchannel_logout_uri: Some(Setting::Clear),
                ..
            }
        ));
        assert_eq!(
            app(json!({ "type": "applications.reveal_secret", "id": ID })).unwrap(),
            IamOperation::ApplicationsRevealSecret { id }
        );
    }

    #[test]
    fn spec_iam_application_detail_3_a_bad_extended_body_is_refused() {
        let many: Vec<Value> = (0..=MAX_URI_ENTRIES)
            .map(|i| json!({ "value": format!("https://a{i}.test/cb"), "enabled": true }))
            .collect();
        let update = |extra: Value| {
            let mut body = json!({ "type": "applications.update", "id": ID });
            for (key, value) in extra.as_object().unwrap() {
                body[key] = value.clone();
            }
            app(body)
        };

        for refused in [
            update(json!({ "access_token_lifetime": 0 })),
            update(json!({ "id_token_lifetime": 2592001 })),
            update(json!({ "refresh_token_lifetime": -3 })),
            update(json!({ "backchannel_logout_uri": "http://a.test/logout" })),
            update(json!({ "backchannel_logout_uri": "com.acme:/logout" })),
            update(json!({ "backchannel_logout_uri": "" })),
            update(json!({ "redirect_uris": many })),
            update(json!({ "post_logout_redirect_uris": many })),
            update(json!({ "post_logout_redirect_uris": [{ "value": "nope", "enabled": true }] })),
            update(json!({ "redirect_uris": ["https://a.test/cb"] })),
            app(json!({ "type": "applications.reveal_secret" })),
            app(json!({ "type": "applications.reveal_secret", "id": "../x" })),
        ] {
            assert!(
                matches!(refused, Err(IamError::Rejected { .. })),
                "{refused:?}"
            );
        }
        assert!(update(json!({ "backchannel_logout_uri": "http://localhost:3000/x" })).is_ok());
    }

    #[test]
    fn spec_iam_application_detail_9_an_update_body_never_reaches_a_log_line() {
        let operation = app(json!({
            "type": "applications.update",
            "id": ID,
            "backchannel_logout_uri": "https://payroll.acme.test/logout",
            "post_logout_redirect_uris": [{ "value": "https://payroll.acme.test/bye", "enabled": true }]
        }))
        .unwrap();

        assert!(!format!("{operation:?}").contains("payroll"));
    }

    #[test]
    fn a_request_id_is_spelled_lowercase_and_hyphenated() {
        let id = RequestId::parse("0B9AD3C44A5F4C3B8D570B2D6D9E1A11").unwrap();

        assert_eq!(id.to_string(), ID);
        assert!(RequestId::parse("not-a-uuid").is_err());
    }

    #[test]
    fn only_a_retry_is_worth_retrying() {
        assert!(
            IamError::Retry {
                message: "x".to_string()
            }
            .is_retry()
        );
        assert!(!IamError::rejected("x").is_retry());
    }

    fn role(body: Value) -> Result<IamOperation, IamError> {
        IamOperation::from_str(body.to_string().as_str())
    }

    #[test]
    fn spec_iam_roles_2_the_five_operations_parse_in_their_newtypes() {
        let id = Uuid::parse_str(ID).unwrap();

        assert_eq!(
            role(json!({ "type": "roles.list" })).unwrap(),
            IamOperation::RolesList {
                page: PageNumber::clamped(1),
                limit: PageSize::clamped(DEFAULT_PAGE_SIZE),
                search: None,
            }
        );
        assert_eq!(
            role(json!({ "type": "roles.list", "page": 3, "limit": 500, "search": " aud " }))
                .unwrap(),
            IamOperation::RolesList {
                page: PageNumber::clamped(3),
                limit: PageSize::clamped(MAX_PAGE_SIZE),
                search: SearchTerm::parse("aud").unwrap(),
            }
        );
        assert_eq!(
            role(json!({ "type": "roles.get", "id": ID })).unwrap(),
            IamOperation::RolesGet { id }
        );
        assert_eq!(
            role(json!({ "type": "roles.create", "name": " Auditor " })).unwrap(),
            IamOperation::RolesCreate {
                name: RoleName::parse("Auditor").unwrap(),
                description: None,
                permissions: Vec::new(),
            }
        );
        assert_eq!(
            role(json!({
                "type": "roles.create", "name": "Auditor", "description": "Reads",
                "permissions": ["a:read", "b", "a:read"]
            }))
            .unwrap(),
            IamOperation::RolesCreate {
                name: RoleName::parse("Auditor").unwrap(),
                description: Some(RoleDescription::parse("Reads").unwrap()),
                permissions: vec![
                    Permission::parse("a:read").unwrap(),
                    Permission::parse("b").unwrap()
                ],
            }
        );
        assert_eq!(
            role(json!({ "type": "roles.delete", "id": ID })).unwrap(),
            IamOperation::RolesDelete { id }
        );
    }

    #[test]
    fn spec_iam_roles_2_an_update_keeps_what_is_present_and_a_null_description_clears() {
        let id = Uuid::parse_str(ID).unwrap();

        assert_eq!(
            role(json!({
                "type": "roles.update", "id": ID, "name": "New", "description": null,
                "require_mfa": true, "permissions": []
            }))
            .unwrap(),
            IamOperation::RolesUpdate {
                id,
                name: Some(RoleName::parse("New").unwrap()),
                description: Some(Setting::Clear),
                require_mfa: Some(true),
                permissions: Some(Vec::new()),
            }
        );
        assert_eq!(
            role(json!({ "type": "roles.update", "id": ID, "description": "Reads" })).unwrap(),
            IamOperation::RolesUpdate {
                id,
                name: None,
                description: Some(Setting::Set(RoleDescription::parse("Reads").unwrap())),
                require_mfa: None,
                permissions: None,
            }
        );
        assert_eq!(
            role(json!({ "type": "roles.update", "id": ID, "permissions": ["a"] })).unwrap(),
            IamOperation::RolesUpdate {
                id,
                name: None,
                description: None,
                require_mfa: None,
                permissions: Some(vec![Permission::parse("a").unwrap()]),
            }
        );
    }

    #[test]
    fn spec_iam_roles_2_an_invalid_role_body_is_rejected() {
        let many: Vec<String> = (0..101).map(|i| format!("p{i}")).collect();
        for body in [
            json!({ "type": "roles.get" }),
            json!({ "type": "roles.get", "id": "nope" }),
            json!({ "type": "roles.create" }),
            json!({ "type": "roles.create", "name": " " }),
            json!({ "type": "roles.create", "name": "a".repeat(101) }),
            json!({ "type": "roles.create", "name": "a\nb" }),
            json!({ "type": "roles.create", "name": "R", "description": "a".repeat(501) }),
            json!({ "type": "roles.create", "name": "R", "description": "a\tb" }),
            json!({ "type": "roles.create", "name": "R", "permissions": ["a b"] }),
            json!({ "type": "roles.create", "name": "R", "permissions": [""] }),
            json!({ "type": "roles.create", "name": "R", "permissions": ["a".repeat(65)] }),
            json!({ "type": "roles.create", "name": "R", "permissions": many }),
            json!({ "type": "roles.update", "id": ID }),
            json!({ "type": "roles.update", "id": ID, "name": "" }),
            json!({ "type": "roles.update", "id": ID, "permissions": ["a/b"] }),
            json!({ "type": "roles.delete" }),
        ] {
            assert!(
                matches!(role(body.clone()), Err(IamError::Rejected { .. })),
                "{body}"
            );
        }
    }

    #[test]
    fn spec_iam_roles_2_no_role_parameter_reaches_a_log_line() {
        for body in [
            json!({ "type": "roles.list", "search": "secretterm" }),
            json!({
                "type": "roles.create", "name": "secretname", "description": "secretdesc",
                "permissions": ["secretperm"]
            }),
            json!({
                "type": "roles.update", "id": ID, "name": "secretname",
                "description": "secretdesc", "permissions": ["secretperm"]
            }),
        ] {
            let shown = format!("{:?}", role(body).unwrap());
            assert!(!shown.contains("secret"), "{shown}");
        }
    }

    fn organisation(body: Value) -> Result<IamOperation, IamError> {
        IamOperation::from_str(body.to_string().as_str())
    }

    #[test]
    fn spec_iam_organisations_2_the_five_operations_parse_in_their_newtypes() {
        let id = Uuid::parse_str(ID).unwrap();

        assert_eq!(
            organisation(json!({ "type": "organisations.list" })).unwrap(),
            IamOperation::OrganisationsList {
                page: PageNumber::clamped(1),
                limit: PageSize::clamped(DEFAULT_PAGE_SIZE),
                search: None,
            }
        );
        assert_eq!(
            organisation(
                json!({ "type": "organisations.list", "page": 3, "limit": 500, "search": " ac " })
            )
            .unwrap(),
            IamOperation::OrganisationsList {
                page: PageNumber::clamped(3),
                limit: PageSize::clamped(MAX_PAGE_SIZE),
                search: SearchTerm::parse("ac").unwrap(),
            }
        );
        assert_eq!(
            organisation(json!({ "type": "organisations.get", "id": ID })).unwrap(),
            IamOperation::OrganisationsGet { id }
        );
        assert_eq!(
            organisation(
                json!({ "type": "organisations.create", "name": " Acme ", "alias": "acme" })
            )
            .unwrap(),
            IamOperation::OrganisationsCreate {
                name: OrganisationName::parse("Acme").unwrap(),
                alias: OrganisationAlias::parse("acme").unwrap(),
                description: None,
                domain: None,
                enabled: true,
                redirect_url: None,
            }
        );
        assert_eq!(
            organisation(json!({
                "type": "organisations.create", "name": "Acme", "alias": "acme",
                "description": "D", "domain": "Acme.COM", "enabled": false,
                "redirect_url": "https://acme.com/cb"
            }))
            .unwrap(),
            IamOperation::OrganisationsCreate {
                name: OrganisationName::parse("Acme").unwrap(),
                alias: OrganisationAlias::parse("acme").unwrap(),
                description: Some(OrganisationDescription::parse("D").unwrap()),
                domain: Some(OrganisationDomain::parse("acme.com").unwrap()),
                enabled: false,
                redirect_url: Some(RedirectUrl::parse("https://acme.com/cb").unwrap()),
            }
        );
        assert_eq!(
            organisation(json!({ "type": "organisations.delete", "id": ID })).unwrap(),
            IamOperation::OrganisationsDelete { id }
        );
    }

    #[test]
    fn spec_iam_organisations_2_an_update_keeps_what_is_present_and_a_null_clears() {
        let id = Uuid::parse_str(ID).unwrap();

        assert_eq!(
            organisation(json!({
                "type": "organisations.update", "id": ID, "name": "New", "alias": "new",
                "description": null, "domain": null, "enabled": true, "redirect_url": null
            }))
            .unwrap(),
            IamOperation::OrganisationsUpdate {
                id,
                name: Some(OrganisationName::parse("New").unwrap()),
                alias: Some(OrganisationAlias::parse("new").unwrap()),
                description: Some(Setting::Clear),
                domain: Some(Setting::Clear),
                enabled: Some(true),
                redirect_url: Some(Setting::Clear),
            }
        );
        assert_eq!(
            organisation(json!({ "type": "organisations.update", "id": ID, "domain": "a.com" }))
                .unwrap(),
            IamOperation::OrganisationsUpdate {
                id,
                name: None,
                alias: None,
                description: None,
                domain: Some(Setting::Set(OrganisationDomain::parse("a.com").unwrap())),
                enabled: None,
                redirect_url: None,
            }
        );
    }

    #[test]
    fn spec_iam_organisations_2_an_invalid_organisation_body_is_rejected() {
        let create = |extra: Value| {
            let mut body =
                json!({ "type": "organisations.create", "name": "Acme", "alias": "acme" });
            for (key, value) in extra.as_object().unwrap() {
                body[key] = value.clone();
            }
            body
        };
        for body in [
            json!({ "type": "organisations.get" }),
            json!({ "type": "organisations.get", "id": "nope" }),
            json!({ "type": "organisations.create", "name": "A" }),
            create(json!({ "name": " " })),
            create(json!({ "name": "a".repeat(101) })),
            create(json!({ "name": "a\nb" })),
            create(json!({ "alias": "" })),
            create(json!({ "alias": "Acme" })),
            create(json!({ "alias": "-a" })),
            create(json!({ "alias": "a_b" })),
            create(json!({ "alias": "a".repeat(64) })),
            create(json!({ "description": "a".repeat(501) })),
            create(json!({ "description": "a\tb" })),
            create(json!({ "domain": "" })),
            create(json!({ "domain": "a b" })),
            create(json!({ "domain": "a..com" })),
            create(json!({ "domain": "-a.com" })),
            create(json!({ "domain": "a.com/x" })),
            create(json!({ "redirect_url": "" })),
            create(json!({ "redirect_url": "http://acme.com" })),
            create(json!({ "redirect_url": "https://acme.com/#x" })),
            create(json!({ "redirect_url": "myapp://cb" })),
            json!({ "type": "organisations.update", "id": ID }),
            json!({ "type": "organisations.update", "id": ID, "name": "" }),
            json!({ "type": "organisations.update", "id": ID, "alias": "Bad" }),
            json!({ "type": "organisations.update", "id": ID, "domain": "a b" }),
            json!({ "type": "organisations.update", "id": ID, "redirect_url": "ftp://a.com" }),
            json!({ "type": "organisations.delete" }),
        ] {
            assert!(
                matches!(organisation(body.clone()), Err(IamError::Rejected { .. })),
                "{body}"
            );
        }
    }

    #[test]
    fn spec_iam_organisations_2_no_organisation_parameter_reaches_a_log_line() {
        for body in [
            json!({ "type": "organisations.list", "search": "secretterm" }),
            json!({
                "type": "organisations.create", "name": "secretname", "alias": "secretalias",
                "description": "secretdesc", "domain": "secret.com",
                "redirect_url": "https://secret.com/cb"
            }),
            json!({
                "type": "organisations.update", "id": ID, "name": "secretname",
                "alias": "secretalias", "description": "secretdesc", "domain": "secret.com",
                "redirect_url": "https://secret.com/cb"
            }),
        ] {
            let shown = format!("{:?}", organisation(body).unwrap());
            assert!(!shown.contains("secret"), "{shown}");
        }
    }

    fn template(body: Value) -> Result<IamOperation, IamError> {
        IamOperation::from_str(body.to_string().as_str())
    }

    #[test]
    fn spec_iam_email_templates_2_the_seven_operations_parse_in_their_newtypes() {
        let id = Uuid::parse_str(ID).unwrap();
        let structure = json!({ "children": [] });

        assert_eq!(
            template(json!({ "type": "email_templates.list" })).unwrap(),
            IamOperation::EmailTemplatesList {
                page: PageNumber::clamped(1),
                limit: PageSize::clamped(DEFAULT_PAGE_SIZE),
                search: None,
                email_type: None,
            }
        );
        assert_eq!(
            template(json!({
                "type": "email_templates.list", "page": 3, "limit": 500, "search": " wel ",
                "email_type": "magic_link"
            }))
            .unwrap(),
            IamOperation::EmailTemplatesList {
                page: PageNumber::clamped(3),
                limit: PageSize::clamped(MAX_PAGE_SIZE),
                search: SearchTerm::parse("wel").unwrap(),
                email_type: Some(EmailType::MagicLink),
            }
        );
        assert_eq!(
            template(json!({ "type": "email_templates.get", "id": ID })).unwrap(),
            IamOperation::EmailTemplatesGet { id }
        );
        assert_eq!(
            template(
                json!({ "type": "email_templates.variables", "email_type": "reset_password" })
            )
            .unwrap(),
            IamOperation::EmailTemplatesVariables {
                email_type: EmailType::ResetPassword
            }
        );
        assert_eq!(
            template(json!({ "type": "email_templates.export", "id": ID, "format": "mjml" }))
                .unwrap(),
            IamOperation::EmailTemplatesExport {
                id,
                format: ExportFormat::Mjml
            }
        );
        assert_eq!(
            template(json!({
                "type": "email_templates.create", "name": " Welcome ",
                "email_type": "email_verification", "mjml": "<mjml/>"
            }))
            .unwrap(),
            IamOperation::EmailTemplatesCreate {
                name: TemplateName::parse("Welcome").unwrap(),
                email_type: EmailType::EmailVerification,
                body: TemplateBody::Mjml("<mjml/>".to_string()),
            }
        );
        assert_eq!(
            template(json!({
                "type": "email_templates.create", "name": "Welcome",
                "email_type": "magic_link", "structure": structure
            }))
            .unwrap(),
            IamOperation::EmailTemplatesCreate {
                name: TemplateName::parse("Welcome").unwrap(),
                email_type: EmailType::MagicLink,
                body: TemplateBody::Structure(structure),
            }
        );
        assert_eq!(
            template(json!({ "type": "email_templates.rename", "id": ID, "name": " New " }))
                .unwrap(),
            IamOperation::EmailTemplatesRename {
                id,
                name: TemplateName::parse("New").unwrap()
            }
        );
        assert_eq!(
            template(json!({
                "type": "email_templates.update", "id": ID, "name": " New ",
                "structure": { "children": [] }
            }))
            .unwrap(),
            IamOperation::EmailTemplatesUpdate {
                id,
                name: Some(TemplateName::parse("New").unwrap()),
                structure: TemplateStructure::parse(json!({ "children": [] })).unwrap()
            }
        );
        for without in [
            json!({ "type": "email_templates.update", "id": ID, "structure": {} }),
            json!({ "type": "email_templates.update", "id": ID, "name": null, "structure": {} }),
        ] {
            assert_eq!(
                template(without).unwrap(),
                IamOperation::EmailTemplatesUpdate {
                    id,
                    name: None,
                    structure: TemplateStructure::parse(json!({})).unwrap()
                }
            );
        }
        assert_eq!(
            template(json!({ "type": "email_templates.delete", "id": ID })).unwrap(),
            IamOperation::EmailTemplatesDelete { id }
        );
    }

    #[test]
    fn spec_iam_email_templates_2_an_invalid_body_is_rejected() {
        let create = |extra: Value| {
            let mut body = json!({
                "type": "email_templates.create", "name": "N", "email_type": "magic_link"
            });
            for (key, value) in extra.as_object().unwrap() {
                body[key] = value.clone();
            }
            body
        };
        for body in [
            json!({ "type": "email_templates.get" }),
            json!({ "type": "email_templates.get", "id": "nope" }),
            json!({ "type": "email_templates.list", "email_type": "welcome" }),
            json!({ "type": "email_templates.variables", "email_type": "welcome" }),
            json!({ "type": "email_templates.export", "id": ID, "format": "pdf" }),
            json!({ "type": "email_templates.rename", "id": ID, "name": " " }),
            json!({ "type": "email_templates.update", "id": ID, "name": " ", "structure": {} }),
            json!({ "type": "email_templates.update", "id": ID, "structure": [] }),
            json!({ "type": "email_templates.update", "id": ID, "structure": null }),
            json!({
                "type": "email_templates.update", "id": ID,
                "structure": { "k": "a".repeat(MAX_TEMPLATE_BODY_BYTES) }
            }),
            json!({ "type": "email_templates.delete" }),
            create(json!({})),
            create(json!({ "mjml": "<m/>", "structure": {} })),
            create(json!({ "mjml": " " })),
            create(json!({ "mjml": "a".repeat(MAX_TEMPLATE_BODY_BYTES + 1) })),
            create(json!({ "structure": [] })),
            create(json!({ "structure": { "k": "a".repeat(MAX_TEMPLATE_BODY_BYTES) } })),
            create(json!({ "mjml": "<m/>", "name": "" })),
            create(json!({ "mjml": "<m/>", "name": "a".repeat(101) })),
            create(json!({ "mjml": "<m/>", "name": "a\nb" })),
        ] {
            assert!(
                matches!(template(body.clone()), Err(IamError::Rejected { .. })),
                "{}",
                body.to_string().chars().take(160).collect::<String>()
            );
        }
        assert!(
            template(json!({
                "type": "email_templates.create", "name": "N", "email_type": "magic_link",
                "mjml": "a".repeat(MAX_TEMPLATE_BODY_BYTES)
            }))
            .is_ok()
        );
    }

    #[test]
    fn spec_iam_email_templates_2_no_template_parameter_reaches_a_log_line() {
        for body in [
            json!({ "type": "email_templates.list", "search": "secretterm" }),
            json!({
                "type": "email_templates.create", "name": "secretname",
                "email_type": "magic_link", "mjml": "secretmjml"
            }),
            json!({
                "type": "email_templates.create", "name": "secretname",
                "email_type": "magic_link", "structure": { "secretkey": "secretvalue" }
            }),
            json!({ "type": "email_templates.rename", "id": ID, "name": "secretname" }),
            json!({
                "type": "email_templates.update", "id": ID, "name": "secretname",
                "structure": { "secretkey": "secretvalue" }
            }),
        ] {
            let shown = format!("{:?}", template(body).unwrap());
            assert!(!shown.contains("secret"), "{shown}");
        }
    }

    const THEME_ID: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a55";

    #[test]
    fn spec_iam_portal_pages_2_the_page_operations_parse_in_their_newtypes() {
        let tree = json!([{ "type": "box" }]);
        let theme_id = Uuid::parse_str(THEME_ID).unwrap();

        assert_eq!(
            template(json!({
                "type": "portal_pages.get", "theme_id": THEME_ID,
                "page_type": "magic_link_request"
            }))
            .unwrap(),
            IamOperation::PortalPagesGet {
                theme_id,
                page_type: PortalPageType::MagicLinkRequest
            }
        );
        assert_eq!(
            template(json!({
                "type": "portal_pages.put", "theme_id": THEME_ID,
                "page_type": "login", "tree": tree
            }))
            .unwrap(),
            IamOperation::PortalPagesPut {
                theme_id,
                page_type: PortalPageType::Login,
                tree: PageTree(tree)
            }
        );
    }

    #[test]
    fn spec_iam_portal_pages_2_a_page_operation_without_a_theme_is_rejected() {
        for body in [
            json!({ "type": "portal_pages.list" }),
            json!({ "type": "portal_pages.get", "page_type": "login" }),
            json!({ "type": "portal_pages.put", "page_type": "login", "tree": [] }),
            json!({ "type": "portal_pages.get", "theme_id": "nope", "page_type": "login" }),
        ] {
            assert!(
                matches!(template(body.clone()), Err(IamError::Rejected { .. })),
                "{body}"
            );
        }
    }

    #[test]
    fn spec_themes_1_the_theme_operations_parse_in_their_newtypes() {
        let theme_id = Uuid::parse_str(THEME_ID).unwrap();
        let tokens = json!({ "colors": { "primaryButton": "#222222" } });
        let tree = json!([{ "type": "box" }]);

        assert_eq!(
            template(json!({ "type": "portal_themes.list" })).unwrap(),
            IamOperation::PortalThemesList
        );
        assert_eq!(
            template(json!({ "type": "portal_themes.get", "theme_id": THEME_ID })).unwrap(),
            IamOperation::PortalThemesGet { theme_id }
        );
        assert_eq!(
            template(json!({
                "type": "portal_themes.create", "name": " Noel ", "tokens": tokens,
                "copy_of": THEME_ID
            }))
            .unwrap(),
            IamOperation::PortalThemesCreate {
                name: ThemeName("Noel".to_string()),
                tokens: Some(ThemeTokens(tokens.clone())),
                copy_of: Some(theme_id),
            }
        );
        assert_eq!(
            template(json!({
                "type": "portal_themes.update", "theme_id": THEME_ID,
                "tokens": tokens, "remove_dark_palette": true
            }))
            .unwrap(),
            IamOperation::PortalThemesUpdate {
                theme_id,
                name: None,
                tokens: Some(ThemeTokens(tokens)),
                remove_dark_palette: true,
            }
        );
        assert_eq!(
            template(json!({ "type": "portal_themes.delete", "theme_id": THEME_ID })).unwrap(),
            IamOperation::PortalThemesDelete { theme_id }
        );
        assert_eq!(
            template(json!({
                "type": "portal_themes.activate", "theme_id": THEME_ID,
                "fill": { "login": tree }
            }))
            .unwrap(),
            IamOperation::PortalThemesActivate {
                theme_id,
                fill: vec![(PortalPageType::Login, PageTree(tree))]
            }
        );
        assert_eq!(
            template(json!({ "type": "portal_themes.activate", "theme_id": THEME_ID })).unwrap(),
            IamOperation::PortalThemesActivate {
                theme_id,
                fill: Vec::new()
            }
        );
        assert_eq!(
            template(json!({ "type": "portal_themes.deactivate" })).unwrap(),
            IamOperation::PortalThemesDeactivate
        );
    }

    #[test]
    fn spec_themes_4_an_invalid_theme_body_is_rejected() {
        for body in [
            json!({ "type": "portal_themes.create", "name": "" }),
            json!({ "type": "portal_themes.create", "name": "a".repeat(81) }),
            json!({ "type": "portal_themes.create", "name": "N", "tokens": [] }),
            json!({ "type": "portal_themes.create", "name": "N", "tokens": { "colors": 1 } }),
            json!({ "type": "portal_themes.create", "name": "N", "tokens": { "x": {} } }),
            json!({ "type": "portal_themes.update", "theme_id": THEME_ID }),
            json!({
                "type": "portal_themes.update", "theme_id": THEME_ID,
                "tokens": { "darkColors": {} }, "remove_dark_palette": true
            }),
            json!({ "type": "portal_themes.activate", "theme_id": THEME_ID, "fill": { "x": [] } }),
            json!({
                "type": "portal_themes.activate", "theme_id": THEME_ID,
                "fill": { "login": {} }
            }),
            json!({ "type": "portal_themes.delete" }),
            json!({ "type": "portal_themes.get" }),
            json!({ "type": "portal_themes.get", "theme_id": "nope" }),
        ] {
            assert!(
                matches!(template(body.clone()), Err(IamError::Rejected { .. })),
                "{body}"
            );
        }
    }

    #[test]
    fn spec_iam_portal_pages_2_an_invalid_body_is_rejected() {
        for body in [
            json!({ "type": "portal_pages.get", "theme_id": THEME_ID }),
            json!({ "type": "portal_pages.get", "theme_id": THEME_ID, "page_type": "nope" }),
            json!({
                "type": "portal_pages.get", "theme_id": THEME_ID, "page_type": "forgotPassword"
            }),
            json!({ "type": "portal_pages.put", "theme_id": THEME_ID, "page_type": "login" }),
            json!({
                "type": "portal_pages.put", "theme_id": THEME_ID, "page_type": "login",
                "tree": {}
            }),
            json!({
                "type": "portal_pages.put", "theme_id": THEME_ID, "page_type": "login",
                "tree": null
            }),
            json!({
                "type": "portal_pages.put", "theme_id": THEME_ID, "page_type": "login",
                "tree": ["a".repeat(MAX_PAGE_TREE_BYTES - 3)]
            }),
        ] {
            assert!(
                matches!(template(body.clone()), Err(IamError::Rejected { .. })),
                "{}",
                body.to_string().chars().take(160).collect::<String>()
            );
        }
        assert!(
            template(json!({
                "type": "portal_pages.put", "theme_id": THEME_ID, "page_type": "login",
                "tree": ["a".repeat(MAX_PAGE_TREE_BYTES - 4)]
            }))
            .is_ok()
        );
    }

    #[test]
    fn spec_iam_portal_pages_2_the_theme_keys_are_camel_case() {
        assert_eq!(PortalPageType::ALL.len(), 14);
        assert_eq!(PortalPageType::ForgotPassword.as_str(), "forgot_password");
        assert_eq!(PortalPageType::ForgotPassword.theme_key(), "forgotPassword");
        assert_eq!(PortalPageType::Login.theme_key(), "login");
        assert_eq!(PortalPageType::AccountChooser.theme_key(), "accountChooser");
    }

    #[test]
    fn spec_iam_portal_pages_2_no_page_tree_reaches_a_log_line() {
        let body = json!({
            "type": "portal_pages.put", "theme_id": THEME_ID, "page_type": "login",
            "tree": [{ "k": "secretvalue" }]
        });
        let shown = format!("{:?}", template(body).unwrap());
        assert!(!shown.contains("secret"), "{shown}");
    }
}
