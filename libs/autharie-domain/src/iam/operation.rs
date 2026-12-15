use std::net::Ipv4Addr;
use std::num::NonZeroU32;

use serde_json::Value;
use uuid::Uuid;

use super::{IamError, IamRealm};
use crate::themes::ThemeTokens;

pub const MAX_PAGE_SIZE: u32 = 50;
pub const DEFAULT_PAGE_SIZE: u32 = 25;
pub const MAX_SEARCH_CHARS: usize = 100;
pub const MAX_DISPLAY_NAME_CHARS: usize = 100;
pub const MAX_EMAIL_CHARS: usize = 254;
pub const MAX_PERSON_NAME_CHARS: usize = 100;
pub const MAX_APPLICATION_NAME_CHARS: usize = 100;
pub const MAX_CLIENT_ID_CHARS: usize = 63;
pub const MAX_REDIRECT_URIS: usize = 10;
pub const MAX_REDIRECT_URI_CHARS: usize = 2048;
pub const MAX_WEB_ORIGINS: usize = 10;
pub const MAX_TOKEN_LIFETIME_SECONDS: i64 = 2_592_000;
pub const MAX_BACKCHANNEL_LOGOUT_URI_CHARS: usize = 2048;
pub const MAX_ROLE_NAME_CHARS: usize = 100;
pub const MAX_ROLE_DESCRIPTION_CHARS: usize = 500;
pub const MAX_ORGANISATION_NAME_CHARS: usize = 100;
pub const MAX_ORGANISATION_ALIAS_CHARS: usize = 63;
pub const MAX_ORGANISATION_DESCRIPTION_CHARS: usize = 500;
pub const MAX_ORGANISATION_DOMAIN_CHARS: usize = 253;
pub const MAX_DOMAIN_LABEL_CHARS: usize = 63;
pub const MAX_PERMISSIONS: usize = 100;
pub const MAX_PERMISSION_CHARS: usize = 64;
pub const MAX_TEMPLATE_NAME_CHARS: usize = 100;
pub const MAX_TEMPLATE_BODY_BYTES: usize = 256 * 1024;
pub const MAX_PAGE_TREE_BYTES: usize = 128 * 1024;
pub const MAX_PORTAL_THEME_NAME_CHARS: usize = 80;
pub const ADMIN_ACCESS_REALM: &str = "master";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IamAccess {
    Read,
    Write,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IamOperationKind {
    ApplicationsList,
    ApplicationsGet,
    AdminAccessIssue,
    AdminUserIssue,
    RealmsCreate,
    UsersList,
    UsersGet,
    UsersCreate,
    UsersSetEnabled,
    UsersResetPassword,
    UsersUnlock,
    UsersRevokeSessions,
    UsersDelete,
    ApplicationsCreate,
    ApplicationsUpdate,
    ApplicationsDelete,
    ApplicationsRevealSecret,
    RolesList,
    RolesGet,
    RolesCreate,
    RolesUpdate,
    RolesDelete,
    OrganisationsList,
    OrganisationsGet,
    OrganisationsCreate,
    OrganisationsUpdate,
    OrganisationsDelete,
    EmailTemplatesList,
    EmailTemplatesGet,
    EmailTemplatesVariables,
    EmailTemplatesExport,
    EmailTemplatesCreate,
    EmailTemplatesRename,
    EmailTemplatesUpdate,
    EmailTemplatesDelete,
    PortalPagesGet,
    PortalPagesPut,
    PortalThemesList,
    PortalThemesGet,
    PortalThemesCreate,
    PortalThemesUpdate,
    PortalThemesDelete,
    PortalThemesActivate,
    PortalThemesDeactivate,
}

impl IamOperationKind {
    pub const ALL: [Self; 44] = [
        Self::ApplicationsList,
        Self::ApplicationsGet,
        Self::AdminAccessIssue,
        Self::AdminUserIssue,
        Self::RealmsCreate,
        Self::UsersList,
        Self::UsersGet,
        Self::UsersCreate,
        Self::UsersSetEnabled,
        Self::UsersResetPassword,
        Self::UsersUnlock,
        Self::UsersRevokeSessions,
        Self::UsersDelete,
        Self::ApplicationsCreate,
        Self::ApplicationsUpdate,
        Self::ApplicationsDelete,
        Self::ApplicationsRevealSecret,
        Self::RolesList,
        Self::RolesGet,
        Self::RolesCreate,
        Self::RolesUpdate,
        Self::RolesDelete,
        Self::OrganisationsList,
        Self::OrganisationsGet,
        Self::OrganisationsCreate,
        Self::OrganisationsUpdate,
        Self::OrganisationsDelete,
        Self::EmailTemplatesList,
        Self::EmailTemplatesGet,
        Self::EmailTemplatesVariables,
        Self::EmailTemplatesExport,
        Self::EmailTemplatesCreate,
        Self::EmailTemplatesRename,
        Self::EmailTemplatesUpdate,
        Self::EmailTemplatesDelete,
        Self::PortalPagesGet,
        Self::PortalPagesPut,
        Self::PortalThemesList,
        Self::PortalThemesGet,
        Self::PortalThemesCreate,
        Self::PortalThemesUpdate,
        Self::PortalThemesDelete,
        Self::PortalThemesActivate,
        Self::PortalThemesDeactivate,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ApplicationsList => "applications.list",
            Self::ApplicationsGet => "applications.get",
            Self::AdminAccessIssue => "admin_access.issue",
            Self::AdminUserIssue => "admin_user.issue",
            Self::RealmsCreate => "realms.create",
            Self::UsersList => "users.list",
            Self::UsersGet => "users.get",
            Self::UsersCreate => "users.create",
            Self::UsersSetEnabled => "users.set_enabled",
            Self::UsersResetPassword => "users.reset_password",
            Self::UsersUnlock => "users.unlock",
            Self::UsersRevokeSessions => "users.revoke_sessions",
            Self::UsersDelete => "users.delete",
            Self::ApplicationsCreate => "applications.create",
            Self::ApplicationsUpdate => "applications.update",
            Self::ApplicationsDelete => "applications.delete",
            Self::ApplicationsRevealSecret => "applications.reveal_secret",
            Self::RolesList => "roles.list",
            Self::RolesGet => "roles.get",
            Self::RolesCreate => "roles.create",
            Self::RolesUpdate => "roles.update",
            Self::RolesDelete => "roles.delete",
            Self::OrganisationsList => "organisations.list",
            Self::OrganisationsGet => "organisations.get",
            Self::OrganisationsCreate => "organisations.create",
            Self::OrganisationsUpdate => "organisations.update",
            Self::OrganisationsDelete => "organisations.delete",
            Self::EmailTemplatesList => "email_templates.list",
            Self::EmailTemplatesGet => "email_templates.get",
            Self::EmailTemplatesVariables => "email_templates.variables",
            Self::EmailTemplatesExport => "email_templates.export",
            Self::EmailTemplatesCreate => "email_templates.create",
            Self::EmailTemplatesRename => "email_templates.rename",
            Self::EmailTemplatesUpdate => "email_templates.update",
            Self::EmailTemplatesDelete => "email_templates.delete",
            Self::PortalPagesGet => "portal_pages.get",
            Self::PortalPagesPut => "portal_pages.put",
            Self::PortalThemesList => "portal_themes.list",
            Self::PortalThemesGet => "portal_themes.get",
            Self::PortalThemesCreate => "portal_themes.create",
            Self::PortalThemesUpdate => "portal_themes.update",
            Self::PortalThemesDelete => "portal_themes.delete",
            Self::PortalThemesActivate => "portal_themes.activate",
            Self::PortalThemesDeactivate => "portal_themes.deactivate",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "applications.list" => Some(Self::ApplicationsList),
            "applications.get" => Some(Self::ApplicationsGet),
            "admin_access.issue" => Some(Self::AdminAccessIssue),
            "admin_user.issue" => Some(Self::AdminUserIssue),
            "realms.create" => Some(Self::RealmsCreate),
            "users.list" => Some(Self::UsersList),
            "users.get" => Some(Self::UsersGet),
            "users.create" => Some(Self::UsersCreate),
            "users.set_enabled" => Some(Self::UsersSetEnabled),
            "users.reset_password" => Some(Self::UsersResetPassword),
            "users.unlock" => Some(Self::UsersUnlock),
            "users.revoke_sessions" => Some(Self::UsersRevokeSessions),
            "users.delete" => Some(Self::UsersDelete),
            "applications.create" => Some(Self::ApplicationsCreate),
            "applications.update" => Some(Self::ApplicationsUpdate),
            "applications.delete" => Some(Self::ApplicationsDelete),
            "applications.reveal_secret" => Some(Self::ApplicationsRevealSecret),
            "roles.list" => Some(Self::RolesList),
            "roles.get" => Some(Self::RolesGet),
            "roles.create" => Some(Self::RolesCreate),
            "roles.update" => Some(Self::RolesUpdate),
            "roles.delete" => Some(Self::RolesDelete),
            "organisations.list" => Some(Self::OrganisationsList),
            "organisations.get" => Some(Self::OrganisationsGet),
            "organisations.create" => Some(Self::OrganisationsCreate),
            "organisations.update" => Some(Self::OrganisationsUpdate),
            "organisations.delete" => Some(Self::OrganisationsDelete),
            "email_templates.list" => Some(Self::EmailTemplatesList),
            "email_templates.get" => Some(Self::EmailTemplatesGet),
            "email_templates.variables" => Some(Self::EmailTemplatesVariables),
            "email_templates.export" => Some(Self::EmailTemplatesExport),
            "email_templates.create" => Some(Self::EmailTemplatesCreate),
            "email_templates.rename" => Some(Self::EmailTemplatesRename),
            "email_templates.update" => Some(Self::EmailTemplatesUpdate),
            "email_templates.delete" => Some(Self::EmailTemplatesDelete),
            "portal_pages.get" => Some(Self::PortalPagesGet),
            "portal_pages.put" => Some(Self::PortalPagesPut),
            "portal_themes.list" => Some(Self::PortalThemesList),
            "portal_themes.get" => Some(Self::PortalThemesGet),
            "portal_themes.create" => Some(Self::PortalThemesCreate),
            "portal_themes.update" => Some(Self::PortalThemesUpdate),
            "portal_themes.delete" => Some(Self::PortalThemesDelete),
            "portal_themes.activate" => Some(Self::PortalThemesActivate),
            "portal_themes.deactivate" => Some(Self::PortalThemesDeactivate),
            _ => None,
        }
    }

    pub fn access(&self) -> IamAccess {
        match self {
            Self::ApplicationsList
            | Self::ApplicationsGet
            | Self::UsersList
            | Self::UsersGet
            | Self::RolesList
            | Self::RolesGet
            | Self::OrganisationsList
            | Self::OrganisationsGet
            | Self::EmailTemplatesList
            | Self::EmailTemplatesGet
            | Self::EmailTemplatesVariables
            | Self::EmailTemplatesExport
            | Self::PortalPagesGet
            | Self::PortalThemesList
            | Self::PortalThemesGet => IamAccess::Read,
            Self::AdminAccessIssue
            | Self::AdminUserIssue
            | Self::RealmsCreate
            | Self::UsersCreate
            | Self::UsersSetEnabled
            | Self::UsersResetPassword
            | Self::UsersUnlock
            | Self::UsersRevokeSessions
            | Self::UsersDelete
            | Self::ApplicationsCreate
            | Self::ApplicationsUpdate
            | Self::ApplicationsDelete
            | Self::ApplicationsRevealSecret
            | Self::RolesCreate
            | Self::RolesUpdate
            | Self::RolesDelete
            | Self::OrganisationsCreate
            | Self::OrganisationsUpdate
            | Self::OrganisationsDelete
            | Self::EmailTemplatesCreate
            | Self::EmailTemplatesRename
            | Self::EmailTemplatesUpdate
            | Self::EmailTemplatesDelete
            | Self::PortalPagesPut
            | Self::PortalThemesCreate
            | Self::PortalThemesUpdate
            | Self::PortalThemesDelete
            | Self::PortalThemesActivate
            | Self::PortalThemesDeactivate => IamAccess::Write,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page(NonZeroU32);

impl Page {
    pub fn parse(value: u32) -> Result<Self, IamError> {
        NonZeroU32::new(value)
            .map(Self)
            .ok_or_else(|| IamError::invalid("pages start at 1"))
    }

    pub fn first() -> Self {
        Self(NonZeroU32::MIN)
    }

    pub fn value(&self) -> u32 {
        self.0.get()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageSize(NonZeroU32);

impl PageSize {
    pub fn parse(value: u32) -> Result<Self, IamError> {
        NonZeroU32::new(value)
            .filter(|size| size.get() <= MAX_PAGE_SIZE)
            .map(Self)
            .ok_or_else(|| IamError::invalid(format!("a page holds 1 to {MAX_PAGE_SIZE} objects")))
    }

    pub fn value(&self) -> u32 {
        self.0.get()
    }
}

impl Default for PageSize {
    fn default() -> Self {
        const SIZE: NonZeroU32 = match NonZeroU32::new(DEFAULT_PAGE_SIZE) {
            Some(size) => size,
            None => NonZeroU32::MIN,
        };

        Self(SIZE)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchTerm(String);

impl SearchTerm {
    pub fn parse(value: &str) -> Result<Option<Self>, IamError> {
        let value = value.trim();

        if value.is_empty() {
            return Ok(None);
        }
        if value.chars().count() > MAX_SEARCH_CHARS {
            return Err(IamError::invalid(format!(
                "a search is at most {MAX_SEARCH_CHARS} characters"
            )));
        }
        if value.chars().any(char::is_control) {
            return Err(IamError::invalid(
                "a search may not hold control characters",
            ));
        }

        Ok(Some(Self(value.to_string())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayName(String);

impl DisplayName {
    pub fn parse(value: &str) -> Result<Option<Self>, IamError> {
        let value = value.trim();

        if value.is_empty() {
            return Ok(None);
        }
        if value.chars().count() > MAX_DISPLAY_NAME_CHARS {
            return Err(IamError::invalid(format!(
                "a display name is at most {MAX_DISPLAY_NAME_CHARS} characters"
            )));
        }
        if value.chars().any(char::is_control) {
            return Err(IamError::invalid(
                "a display name may not hold control characters",
            ));
        }

        Ok(Some(Self(value.to_string())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserEmail(String);

impl UserEmail {
    pub fn parse(value: &str) -> Result<Self, IamError> {
        let value = value.trim();

        if value.is_empty() {
            return Err(IamError::invalid("an email is required"));
        }
        if value.chars().count() > MAX_EMAIL_CHARS {
            return Err(IamError::invalid(format!(
                "an email is at most {MAX_EMAIL_CHARS} characters"
            )));
        }
        if value.chars().any(char::is_control) {
            return Err(IamError::invalid(
                "an email may not hold control characters",
            ));
        }

        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonName(String);

impl PersonName {
    pub fn parse(value: &str) -> Result<Option<Self>, IamError> {
        let value = value.trim();

        if value.is_empty() {
            return Ok(None);
        }
        if value.chars().count() > MAX_PERSON_NAME_CHARS {
            return Err(IamError::invalid(format!(
                "a name is at most {MAX_PERSON_NAME_CHARS} characters"
            )));
        }
        if value.chars().any(char::is_control) {
            return Err(IamError::invalid("a name may not hold control characters"));
        }

        Ok(Some(Self(value.to_string())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplicationName(String);

impl ApplicationName {
    pub fn parse(value: &str) -> Result<Self, IamError> {
        let value = value.trim();

        if value.is_empty() {
            return Err(IamError::invalid("an application name is required"));
        }
        if value.chars().count() > MAX_APPLICATION_NAME_CHARS {
            return Err(IamError::invalid(format!(
                "an application name is at most {MAX_APPLICATION_NAME_CHARS} characters"
            )));
        }
        if value.chars().any(char::is_control) {
            return Err(IamError::invalid(
                "an application name may not hold control characters",
            ));
        }

        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplicationKind {
    Spa,
    Native,
    Web,
    M2m,
}

impl ApplicationKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Spa => "spa",
            Self::Native => "native",
            Self::Web => "web",
            Self::M2m => "m2m",
        }
    }

    pub fn parse(value: &str) -> Result<Self, IamError> {
        match value {
            "spa" => Ok(Self::Spa),
            "native" => Ok(Self::Native),
            "web" => Ok(Self::Web),
            "m2m" => Ok(Self::M2m),
            _ => Err(IamError::invalid(
                "an application kind is spa, native, web or m2m",
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientId(String);

impl ClientId {
    pub fn parse(value: &str) -> Result<Self, IamError> {
        let value = value.trim();
        let mut chars = value.chars();
        let first_ok = chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        let rest_ok =
            chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');

        if !first_ok || !rest_ok || value.len() > MAX_CLIENT_ID_CHARS {
            return Err(IamError::invalid(format!(
                "a client id is 1 to {MAX_CLIENT_ID_CHARS} lowercase letters, digits, '-' or '_', starting with a letter or a digit"
            )));
        }

        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

struct Authority<'a> {
    host: &'a str,
}

impl<'a> Authority<'a> {
    fn parse(value: &'a str) -> Option<Self> {
        let (host, port) = if value.starts_with('[') {
            let end = value.find(']')?;
            let inner = &value[1..end];
            if inner.is_empty()
                || !inner
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.')
            {
                return None;
            }
            let tail = &value[end + 1..];
            let port = if tail.is_empty() {
                None
            } else {
                Some(tail.strip_prefix(':')?)
            };
            (&value[..=end], port)
        } else {
            match value.rsplit_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (value, None),
            }
        };

        if let Some(port) = port
            && (port.is_empty()
                || port.len() > 5
                || !port.chars().all(|c| c.is_ascii_digit())
                || port.parse::<u16>().is_err())
        {
            return None;
        }
        if !host.starts_with('[')
            && (host.is_empty()
                || !host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.'))
        {
            return None;
        }

        Some(Self { host })
    }

    fn is_loopback(&self) -> bool {
        self.host.eq_ignore_ascii_case("localhost")
            || self.host == "[::1]"
            || self
                .host
                .parse::<Ipv4Addr>()
                .is_ok_and(|address| address.is_loopback())
    }
}

fn split_scheme(value: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = value.split_once(':')?;
    let mut chars = scheme.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));

    valid.then_some((scheme, rest))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedirectUri(String);

impl RedirectUri {
    pub fn parse(value: &str, allow_custom_scheme: bool) -> Result<Self, IamError> {
        let invalid = || IamError::invalid("a redirect URI is not valid");

        if value.is_empty() || value.chars().count() > MAX_REDIRECT_URI_CHARS {
            return Err(IamError::invalid(format!(
                "a redirect URI is 1 to {MAX_REDIRECT_URI_CHARS} characters"
            )));
        }
        if value.chars().any(|c| c.is_control() || c.is_whitespace()) || value.contains('#') {
            return Err(invalid());
        }

        let (scheme, rest) = split_scheme(value).ok_or_else(invalid)?;
        let scheme = scheme.to_ascii_lowercase();

        match scheme.as_str() {
            "https" | "http" => {
                let rest = rest.strip_prefix("//").ok_or_else(invalid)?;
                let end = rest.find(['/', '?']).unwrap_or(rest.len());
                let authority = Authority::parse(&rest[..end]).ok_or_else(invalid)?;
                if scheme == "http" && !authority.is_loopback() {
                    return Err(IamError::invalid(
                        "a redirect URI is https, or http on localhost",
                    ));
                }
            }
            "javascript" | "data" | "vbscript" | "file" | "about" | "blob" => {
                return Err(invalid());
            }
            _ => {
                if !allow_custom_scheme || rest.is_empty() {
                    return Err(IamError::invalid(
                        "a custom scheme redirect URI is for native applications only",
                    ));
                }
            }
        }

        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebOrigin(String);

impl WebOrigin {
    pub fn parse(value: &str) -> Result<Self, IamError> {
        let invalid = || IamError::invalid("a web origin is scheme://host[:port] and nothing else");

        if value.is_empty() || value.chars().count() > MAX_REDIRECT_URI_CHARS {
            return Err(invalid());
        }
        let (scheme, rest) = split_scheme(value).ok_or_else(invalid)?;
        if !matches!(scheme.to_ascii_lowercase().as_str(), "https" | "http") {
            return Err(invalid());
        }
        let authority = rest.strip_prefix("//").ok_or_else(invalid)?;
        Authority::parse(authority).ok_or_else(invalid)?;

        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn parse_list<T: PartialEq>(
    values: &[&str],
    max: usize,
    label: &str,
    parse: impl Fn(&str) -> Result<T, IamError>,
) -> Result<Vec<T>, IamError> {
    if values.len() > max {
        return Err(IamError::invalid(format!("at most {max} {label}")));
    }
    let mut parsed: Vec<T> = Vec::with_capacity(values.len());
    for value in values {
        let item = parse(value)?;
        if !parsed.contains(&item) {
            parsed.push(item);
        }
    }

    Ok(parsed)
}

fn redirect_uris(values: &[&str], allow_custom_scheme: bool) -> Result<Vec<RedirectUri>, IamError> {
    parse_list(values, MAX_REDIRECT_URIS, "redirect URIs", |value| {
        RedirectUri::parse(value, allow_custom_scheme)
    })
}

fn web_origins(values: &[&str]) -> Result<Vec<WebOrigin>, IamError> {
    parse_list(values, MAX_WEB_ORIGINS, "web origins", WebOrigin::parse)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenLifetime(u32);

impl TokenLifetime {
    pub fn parse(seconds: i64) -> Result<Self, IamError> {
        u32::try_from(seconds)
            .ok()
            .filter(|seconds| (1..=MAX_TOKEN_LIFETIME_SECONDS as u32).contains(seconds))
            .map(Self)
            .ok_or_else(|| {
                IamError::invalid(format!(
                    "a token lifetime is 1 to {MAX_TOKEN_LIFETIME_SECONDS} seconds"
                ))
            })
    }

    pub fn seconds(&self) -> u32 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackchannelLogoutUri(String);

impl BackchannelLogoutUri {
    pub fn parse(value: &str) -> Result<Self, IamError> {
        RedirectUri::parse(value, false).map_err(|_| {
            IamError::invalid(format!(
                "a backchannel logout URI is an absolute https URI (http on localhost), at most {MAX_BACKCHANNEL_LOGOUT_URI_CHARS} characters"
            ))
        })?;

        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting<T> {
    Set(T),
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedirectEntry {
    pub value: RedirectUri,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct RedirectEntryInput<'a> {
    pub value: &'a str,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ApplicationUpdateInput<'a> {
    pub name: Option<&'a str>,
    pub enabled: Option<bool>,
    pub consent_required: Option<bool>,
    pub require_pkce: Option<bool>,
    pub direct_access_grants_enabled: Option<bool>,
    pub oauth_device_code_grant_enabled: Option<bool>,
    pub access_token_lifetime: Option<Option<i64>>,
    pub refresh_token_lifetime: Option<Option<i64>>,
    pub id_token_lifetime: Option<Option<i64>>,
    pub temporary_token_lifetime: Option<Option<i64>>,
    pub backchannel_logout_uri: Option<Option<&'a str>>,
    pub backchannel_logout_session_required: Option<bool>,
    pub redirect_uris: Option<&'a [RedirectEntryInput<'a>]>,
    pub post_logout_redirect_uris: Option<&'a [RedirectEntryInput<'a>]>,
    pub web_origins: Option<&'a [&'a str]>,
}

fn lifetime(value: Option<Option<i64>>) -> Result<Option<Setting<TokenLifetime>>, IamError> {
    value
        .map(|value| {
            value.map_or(Ok(Setting::Clear), |s| {
                TokenLifetime::parse(s).map(Setting::Set)
            })
        })
        .transpose()
}

fn redirect_entries(
    values: &[RedirectEntryInput<'_>],
    label: &str,
) -> Result<Vec<RedirectEntry>, IamError> {
    if values.len() > MAX_REDIRECT_URIS {
        return Err(IamError::invalid(format!(
            "at most {MAX_REDIRECT_URIS} {label}"
        )));
    }
    let mut parsed: Vec<RedirectEntry> = Vec::with_capacity(values.len());
    for entry in values {
        let value = RedirectUri::parse(entry.value, true)?;
        if !parsed.iter().any(|known| known.value == value) {
            parsed.push(RedirectEntry {
                value,
                enabled: entry.enabled,
            });
        }
    }

    Ok(parsed)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleName(String);

impl RoleName {
    pub fn parse(value: &str) -> Result<Self, IamError> {
        let value = value.trim();

        if value.is_empty() {
            return Err(IamError::invalid("a role name is required"));
        }
        if value.chars().count() > MAX_ROLE_NAME_CHARS {
            return Err(IamError::invalid(format!(
                "a role name is at most {MAX_ROLE_NAME_CHARS} characters"
            )));
        }
        if value.chars().any(char::is_control) {
            return Err(IamError::invalid(
                "a role name may not hold control characters",
            ));
        }

        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleDescription(String);

impl RoleDescription {
    pub fn parse(value: &str) -> Result<Self, IamError> {
        if value.chars().count() > MAX_ROLE_DESCRIPTION_CHARS {
            return Err(IamError::invalid(format!(
                "a role description is at most {MAX_ROLE_DESCRIPTION_CHARS} characters"
            )));
        }
        if value.chars().any(char::is_control) {
            return Err(IamError::invalid(
                "a role description may not hold control characters",
            ));
        }

        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Permission(String);

impl Permission {
    pub fn parse(value: &str) -> Result<Self, IamError> {
        let valid = !value.is_empty()
            && value.len() <= MAX_PERMISSION_CHARS
            && value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'));

        if !valid {
            return Err(IamError::invalid(format!(
                "a permission is 1 to {MAX_PERMISSION_CHARS} letters, digits, '_', '.', ':' or '-'"
            )));
        }

        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn permissions(values: &[&str]) -> Result<Vec<Permission>, IamError> {
    parse_list(values, MAX_PERMISSIONS, "permissions", Permission::parse)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RoleUpdateInput<'a> {
    pub name: Option<&'a str>,
    pub description: Option<Option<&'a str>>,
    pub require_mfa: Option<bool>,
    pub permissions: Option<&'a [&'a str]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganisationName(String);

impl OrganisationName {
    pub fn parse(value: &str) -> Result<Self, IamError> {
        let value = value.trim();

        if value.is_empty() {
            return Err(IamError::invalid("an organisation name is required"));
        }
        if value.chars().count() > MAX_ORGANISATION_NAME_CHARS {
            return Err(IamError::invalid(format!(
                "an organisation name is at most {MAX_ORGANISATION_NAME_CHARS} characters"
            )));
        }
        if value.chars().any(char::is_control) {
            return Err(IamError::invalid(
                "an organisation name may not hold control characters",
            ));
        }

        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganisationAlias(String);

impl OrganisationAlias {
    pub fn parse(value: &str) -> Result<Self, IamError> {
        let mut chars = value.chars();
        let first_ok = chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        let rest_ok = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');

        if !first_ok || !rest_ok || value.len() > MAX_ORGANISATION_ALIAS_CHARS {
            return Err(IamError::invalid(format!(
                "an organisation alias is 1 to {MAX_ORGANISATION_ALIAS_CHARS} lowercase letters, digits or '-', starting with a letter or a digit"
            )));
        }

        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganisationDescription(String);

impl OrganisationDescription {
    pub fn parse(value: &str) -> Result<Self, IamError> {
        if value.chars().count() > MAX_ORGANISATION_DESCRIPTION_CHARS {
            return Err(IamError::invalid(format!(
                "an organisation description is at most {MAX_ORGANISATION_DESCRIPTION_CHARS} characters"
            )));
        }
        if value.chars().any(char::is_control) {
            return Err(IamError::invalid(
                "an organisation description may not hold control characters",
            ));
        }

        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganisationDomain(String);

impl OrganisationDomain {
    pub fn parse(value: &str) -> Result<Self, IamError> {
        let value = value.to_ascii_lowercase();
        let valid = !value.is_empty()
            && value.len() <= MAX_ORGANISATION_DOMAIN_CHARS
            && value.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= MAX_DOMAIN_LABEL_CHARS
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            });

        if !valid {
            return Err(IamError::invalid(format!(
                "an organisation domain is a hostname of at most {MAX_ORGANISATION_DOMAIN_CHARS} characters"
            )));
        }

        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedirectUrl(String);

impl RedirectUrl {
    pub fn parse(value: &str) -> Result<Self, IamError> {
        RedirectUri::parse(value, false).map_err(|_| {
            IamError::invalid(format!(
                "a redirect URL is an absolute https URL (http on localhost), at most {MAX_REDIRECT_URI_CHARS} characters, without a fragment"
            ))
        })?;

        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct OrganisationUpdateInput<'a> {
    pub name: Option<&'a str>,
    pub alias: Option<&'a str>,
    pub description: Option<Option<&'a str>>,
    pub domain: Option<Option<&'a str>>,
    pub enabled: Option<bool>,
    pub redirect_url: Option<Option<&'a str>>,
}

fn setting<T>(
    value: Option<Option<&str>>,
    parse: impl Fn(&str) -> Result<T, IamError>,
) -> Result<Option<Setting<T>>, IamError> {
    value
        .map(|value| value.map_or(Ok(Setting::Clear), |text| parse(text).map(Setting::Set)))
        .transpose()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

    pub fn as_str(&self) -> &'static str {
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

    pub fn parse(value: &str) -> Result<Self, IamError> {
        Self::ALL
            .into_iter()
            .find(|page| page.as_str() == value)
            .ok_or_else(|| IamError::invalid("unknown portal page type"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageTree(Value);

impl PageTree {
    pub fn parse(value: &Value) -> Result<Self, IamError> {
        if !value.is_array() {
            return Err(IamError::invalid("a page tree is a JSON array"));
        }
        let size = serde_json::to_vec(value)
            .map_err(|_| IamError::invalid("the page tree is not valid JSON"))?
            .len();
        if size > MAX_PAGE_TREE_BYTES {
            return Err(IamError::invalid(format!(
                "a page tree is at most {} KiB",
                MAX_PAGE_TREE_BYTES / 1024
            )));
        }

        Ok(Self(value.clone()))
    }

    pub fn as_value(&self) -> &Value {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortalThemeName(String);

impl PortalThemeName {
    pub fn parse(value: &str) -> Result<Self, IamError> {
        let value = value.trim();

        if value.is_empty() {
            return Err(IamError::invalid("a theme name is required"));
        }
        if value.chars().count() > MAX_PORTAL_THEME_NAME_CHARS {
            return Err(IamError::invalid(format!(
                "a theme name is at most {MAX_PORTAL_THEME_NAME_CHARS} characters"
            )));
        }
        if value.chars().any(char::is_control) {
            return Err(IamError::invalid(
                "a theme name may not hold control characters",
            ));
        }

        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortalThemeTokens(Value);

impl PortalThemeTokens {
    pub fn parse(value: &Value) -> Result<Self, IamError> {
        ThemeTokens::parse(value).map_err(|error| IamError::invalid(error.to_string()))?;

        Ok(Self(value.clone()))
    }

    pub fn has_dark_colors(&self) -> bool {
        self.0.get("darkColors").is_some()
    }

    pub fn as_value(&self) -> &Value {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateName(String);

impl TemplateName {
    pub fn parse(value: &str) -> Result<Self, IamError> {
        let value = value.trim();

        if value.is_empty() {
            return Err(IamError::invalid("a template name is required"));
        }
        if value.chars().count() > MAX_TEMPLATE_NAME_CHARS {
            return Err(IamError::invalid(format!(
                "a template name is at most {MAX_TEMPLATE_NAME_CHARS} characters"
            )));
        }
        if value.chars().any(char::is_control) {
            return Err(IamError::invalid(
                "a template name may not hold control characters",
            ));
        }

        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailType {
    ResetPassword,
    MagicLink,
    EmailVerification,
}

impl EmailType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ResetPassword => "reset_password",
            Self::MagicLink => "magic_link",
            Self::EmailVerification => "email_verification",
        }
    }

    pub fn parse(value: &str) -> Result<Self, IamError> {
        match value {
            "reset_password" => Ok(Self::ResetPassword),
            "magic_link" => Ok(Self::MagicLink),
            "email_verification" => Ok(Self::EmailVerification),
            _ => Err(IamError::invalid(
                "an email type is reset_password, magic_link or email_verification",
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Json,
    Mjml,
}

impl ExportFormat {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Mjml => "mjml",
        }
    }

    pub fn parse(value: &str) -> Result<Self, IamError> {
        match value {
            "json" => Ok(Self::Json),
            "mjml" => Ok(Self::Mjml),
            _ => Err(IamError::invalid("an export format is json or mjml")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateBody {
    Mjml(String),
    Structure(Value),
}

impl TemplateBody {
    pub fn parse(mjml: Option<&str>, structure: Option<&Value>) -> Result<Self, IamError> {
        match (mjml, structure) {
            (Some(_), Some(_)) => Err(IamError::invalid(
                "a template takes either mjml or a structure, not both",
            )),
            (None, None) => Err(IamError::invalid(
                "a template needs either mjml or a structure",
            )),
            (Some(mjml), None) => {
                if mjml.trim().is_empty() {
                    return Err(IamError::invalid("the mjml is empty"));
                }
                if mjml.len() > MAX_TEMPLATE_BODY_BYTES {
                    return Err(IamError::invalid(format!(
                        "the mjml is at most {} KiB",
                        MAX_TEMPLATE_BODY_BYTES / 1024
                    )));
                }

                Ok(Self::Mjml(mjml.to_string()))
            }
            (None, Some(structure)) => Ok(Self::Structure(TemplateStructure::parse(structure)?.0)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateStructure(Value);

impl TemplateStructure {
    pub fn parse(structure: &Value) -> Result<Self, IamError> {
        if !structure.is_object() {
            return Err(IamError::invalid("a structure is a JSON object"));
        }
        let size = serde_json::to_vec(structure)
            .map_err(|_| IamError::invalid("the structure is not valid JSON"))?
            .len();
        if size > MAX_TEMPLATE_BODY_BYTES {
            return Err(IamError::invalid(format!(
                "the structure is at most {} KiB",
                MAX_TEMPLATE_BODY_BYTES / 1024
            )));
        }

        Ok(Self(structure.clone()))
    }

    pub fn as_value(&self) -> &Value {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IamOperation {
    ApplicationsList {
        page: Page,
        limit: PageSize,
        search: Option<SearchTerm>,
    },
    ApplicationsGet {
        id: Uuid,
    },
    AdminAccessIssue,
    AdminUserIssue,
    RealmsCreate {
        name: IamRealm,
        display_name: Option<DisplayName>,
    },
    UsersList {
        page: Page,
        limit: PageSize,
        search: Option<SearchTerm>,
    },
    UsersGet {
        id: Uuid,
    },
    UsersCreate {
        email: UserEmail,
        firstname: Option<PersonName>,
        lastname: Option<PersonName>,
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
        page: Page,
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
        page: Page,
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
        page: Page,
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
        name: PortalThemeName,
        tokens: Option<PortalThemeTokens>,
        copy_of: Option<Uuid>,
    },
    PortalThemesUpdate {
        theme_id: Uuid,
        name: Option<PortalThemeName>,
        tokens: Option<PortalThemeTokens>,
        remove_dark_palette: Option<bool>,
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

impl IamOperation {
    pub fn applications_list(
        page: Option<u32>,
        limit: Option<u32>,
        search: Option<&str>,
    ) -> Result<Self, IamError> {
        Ok(Self::ApplicationsList {
            page: page.map_or(Ok(Page::first()), Page::parse)?,
            limit: limit.map_or(Ok(PageSize::default()), PageSize::parse)?,
            search: search.map(SearchTerm::parse).transpose()?.flatten(),
        })
    }

    pub fn users_list(
        page: Option<u32>,
        limit: Option<u32>,
        search: Option<&str>,
    ) -> Result<Self, IamError> {
        Ok(Self::UsersList {
            page: page.map_or(Ok(Page::first()), Page::parse)?,
            limit: limit.map_or(Ok(PageSize::default()), PageSize::parse)?,
            search: search.map(SearchTerm::parse).transpose()?.flatten(),
        })
    }

    pub fn users_create(
        email: &str,
        firstname: Option<&str>,
        lastname: Option<&str>,
    ) -> Result<Self, IamError> {
        Ok(Self::UsersCreate {
            email: UserEmail::parse(email)?,
            firstname: firstname.map(PersonName::parse).transpose()?.flatten(),
            lastname: lastname.map(PersonName::parse).transpose()?.flatten(),
        })
    }

    pub fn applications_create(
        name: &str,
        kind: ApplicationKind,
        client_id: &str,
        redirect_uris_in: Option<&[&str]>,
        web_origins_in: Option<&[&str]>,
    ) -> Result<Self, IamError> {
        let name = ApplicationName::parse(name)?;
        let client_id = ClientId::parse(client_id)?;
        let redirect_uris = redirect_uris(
            redirect_uris_in.unwrap_or_default(),
            kind == ApplicationKind::Native,
        )?;
        let web_origins = web_origins(web_origins_in.unwrap_or_default())?;

        if kind == ApplicationKind::M2m && (!redirect_uris.is_empty() || !web_origins.is_empty()) {
            return Err(IamError::invalid(
                "a machine-to-machine application takes no redirect URI or web origin",
            ));
        }

        Ok(Self::ApplicationsCreate {
            name,
            kind,
            client_id,
            redirect_uris,
            web_origins,
        })
    }

    pub fn applications_update(
        id: Uuid,
        input: ApplicationUpdateInput<'_>,
    ) -> Result<Self, IamError> {
        let name = input.name.map(ApplicationName::parse).transpose()?;
        let access_token_lifetime = lifetime(input.access_token_lifetime)?;
        let refresh_token_lifetime = lifetime(input.refresh_token_lifetime)?;
        let id_token_lifetime = lifetime(input.id_token_lifetime)?;
        let temporary_token_lifetime = lifetime(input.temporary_token_lifetime)?;
        let backchannel_logout_uri = input
            .backchannel_logout_uri
            .map(|value| {
                value.map_or(Ok(Setting::Clear), |uri| {
                    BackchannelLogoutUri::parse(uri).map(Setting::Set)
                })
            })
            .transpose()?;
        let redirect_uris = input
            .redirect_uris
            .map(|values| redirect_entries(values, "redirect URIs"))
            .transpose()?;
        let post_logout_redirect_uris = input
            .post_logout_redirect_uris
            .map(|values| redirect_entries(values, "post logout redirect URIs"))
            .transpose()?;
        let web_origins = input.web_origins.map(web_origins).transpose()?;

        let changes_nothing = name.is_none()
            && input.enabled.is_none()
            && input.consent_required.is_none()
            && input.require_pkce.is_none()
            && input.direct_access_grants_enabled.is_none()
            && input.oauth_device_code_grant_enabled.is_none()
            && access_token_lifetime.is_none()
            && refresh_token_lifetime.is_none()
            && id_token_lifetime.is_none()
            && temporary_token_lifetime.is_none()
            && backchannel_logout_uri.is_none()
            && input.backchannel_logout_session_required.is_none()
            && redirect_uris.is_none()
            && post_logout_redirect_uris.is_none()
            && web_origins.is_none();
        if changes_nothing {
            return Err(IamError::invalid("an update changes at least one field"));
        }

        Ok(Self::ApplicationsUpdate {
            id,
            name,
            enabled: input.enabled,
            consent_required: input.consent_required,
            require_pkce: input.require_pkce,
            direct_access_grants_enabled: input.direct_access_grants_enabled,
            oauth_device_code_grant_enabled: input.oauth_device_code_grant_enabled,
            access_token_lifetime,
            refresh_token_lifetime,
            id_token_lifetime,
            temporary_token_lifetime,
            backchannel_logout_uri,
            backchannel_logout_session_required: input.backchannel_logout_session_required,
            redirect_uris,
            post_logout_redirect_uris,
            web_origins,
        })
    }

    pub fn roles_list(
        page: Option<u32>,
        limit: Option<u32>,
        search: Option<&str>,
    ) -> Result<Self, IamError> {
        Ok(Self::RolesList {
            page: page.map_or(Ok(Page::first()), Page::parse)?,
            limit: limit.map_or(Ok(PageSize::default()), PageSize::parse)?,
            search: search.map(SearchTerm::parse).transpose()?.flatten(),
        })
    }

    pub fn roles_create(
        name: &str,
        description: Option<&str>,
        permissions_in: Option<&[&str]>,
    ) -> Result<Self, IamError> {
        Ok(Self::RolesCreate {
            name: RoleName::parse(name)?,
            description: description.map(RoleDescription::parse).transpose()?,
            permissions: permissions(permissions_in.unwrap_or_default())?,
        })
    }

    pub fn roles_update(id: Uuid, input: RoleUpdateInput<'_>) -> Result<Self, IamError> {
        let name = input.name.map(RoleName::parse).transpose()?;
        let description = input
            .description
            .map(|value| {
                value.map_or(Ok(Setting::Clear), |text| {
                    RoleDescription::parse(text).map(Setting::Set)
                })
            })
            .transpose()?;
        let permissions = input.permissions.map(permissions).transpose()?;

        if name.is_none()
            && description.is_none()
            && input.require_mfa.is_none()
            && permissions.is_none()
        {
            return Err(IamError::invalid("an update changes at least one field"));
        }

        Ok(Self::RolesUpdate {
            id,
            name,
            description,
            require_mfa: input.require_mfa,
            permissions,
        })
    }

    pub fn organisations_list(
        page: Option<u32>,
        limit: Option<u32>,
        search: Option<&str>,
    ) -> Result<Self, IamError> {
        Ok(Self::OrganisationsList {
            page: page.map_or(Ok(Page::first()), Page::parse)?,
            limit: limit.map_or(Ok(PageSize::default()), PageSize::parse)?,
            search: search.map(SearchTerm::parse).transpose()?.flatten(),
        })
    }

    pub fn organisations_create(
        name: &str,
        alias: &str,
        description: Option<&str>,
        domain: Option<&str>,
        enabled: Option<bool>,
        redirect_url: Option<&str>,
    ) -> Result<Self, IamError> {
        Ok(Self::OrganisationsCreate {
            name: OrganisationName::parse(name)?,
            alias: OrganisationAlias::parse(alias)?,
            description: description
                .map(OrganisationDescription::parse)
                .transpose()?,
            domain: domain.map(OrganisationDomain::parse).transpose()?,
            enabled: enabled.unwrap_or(true),
            redirect_url: redirect_url.map(RedirectUrl::parse).transpose()?,
        })
    }

    pub fn organisations_update(
        id: Uuid,
        input: OrganisationUpdateInput<'_>,
    ) -> Result<Self, IamError> {
        let name = input.name.map(OrganisationName::parse).transpose()?;
        let alias = input.alias.map(OrganisationAlias::parse).transpose()?;
        let description = setting(input.description, OrganisationDescription::parse)?;
        let domain = setting(input.domain, OrganisationDomain::parse)?;
        let redirect_url = setting(input.redirect_url, RedirectUrl::parse)?;

        if name.is_none()
            && alias.is_none()
            && description.is_none()
            && domain.is_none()
            && input.enabled.is_none()
            && redirect_url.is_none()
        {
            return Err(IamError::invalid("an update changes at least one field"));
        }

        Ok(Self::OrganisationsUpdate {
            id,
            name,
            alias,
            description,
            domain,
            enabled: input.enabled,
            redirect_url,
        })
    }

    pub fn email_templates_list(
        page: Option<u32>,
        limit: Option<u32>,
        search: Option<&str>,
        email_type: Option<&str>,
    ) -> Result<Self, IamError> {
        Ok(Self::EmailTemplatesList {
            page: page.map_or(Ok(Page::first()), Page::parse)?,
            limit: limit.map_or(Ok(PageSize::default()), PageSize::parse)?,
            search: search.map(SearchTerm::parse).transpose()?.flatten(),
            email_type: email_type.map(EmailType::parse).transpose()?,
        })
    }

    pub fn email_templates_variables(email_type: &str) -> Result<Self, IamError> {
        Ok(Self::EmailTemplatesVariables {
            email_type: EmailType::parse(email_type)?,
        })
    }

    pub fn email_templates_export(id: Uuid, format: &str) -> Result<Self, IamError> {
        Ok(Self::EmailTemplatesExport {
            id,
            format: ExportFormat::parse(format)?,
        })
    }

    pub fn email_templates_create(
        name: &str,
        email_type: &str,
        mjml: Option<&str>,
        structure: Option<&Value>,
    ) -> Result<Self, IamError> {
        Ok(Self::EmailTemplatesCreate {
            name: TemplateName::parse(name)?,
            email_type: EmailType::parse(email_type)?,
            body: TemplateBody::parse(mjml, structure)?,
        })
    }

    pub fn email_templates_rename(id: Uuid, name: &str) -> Result<Self, IamError> {
        Ok(Self::EmailTemplatesRename {
            id,
            name: TemplateName::parse(name)?,
        })
    }

    pub fn email_templates_update(
        id: Uuid,
        name: Option<&str>,
        structure: &Value,
    ) -> Result<Self, IamError> {
        Ok(Self::EmailTemplatesUpdate {
            id,
            name: name.map(TemplateName::parse).transpose()?,
            structure: TemplateStructure::parse(structure)?,
        })
    }

    pub fn portal_pages_get(theme_id: Uuid, page_type: &str) -> Result<Self, IamError> {
        Ok(Self::PortalPagesGet {
            theme_id,
            page_type: PortalPageType::parse(page_type)?,
        })
    }

    pub fn portal_pages_put(
        theme_id: Uuid,
        page_type: &str,
        tree: &Value,
    ) -> Result<Self, IamError> {
        Ok(Self::PortalPagesPut {
            theme_id,
            page_type: PortalPageType::parse(page_type)?,
            tree: PageTree::parse(tree)?,
        })
    }

    pub fn portal_themes_create(
        name: &str,
        tokens: Option<&Value>,
        copy_of: Option<Uuid>,
    ) -> Result<Self, IamError> {
        Ok(Self::PortalThemesCreate {
            name: PortalThemeName::parse(name)?,
            tokens: tokens.map(PortalThemeTokens::parse).transpose()?,
            copy_of,
        })
    }

    pub fn portal_themes_update(
        theme_id: Uuid,
        name: Option<&str>,
        tokens: Option<&Value>,
        remove_dark_palette: Option<bool>,
    ) -> Result<Self, IamError> {
        let name = name.map(PortalThemeName::parse).transpose()?;
        let tokens = tokens.map(PortalThemeTokens::parse).transpose()?;

        if name.is_none() && tokens.is_none() && remove_dark_palette.is_none() {
            return Err(IamError::invalid(
                "an update changes at least one of the name, the tokens or the dark palette",
            ));
        }
        if remove_dark_palette == Some(true)
            && tokens
                .as_ref()
                .is_some_and(PortalThemeTokens::has_dark_colors)
        {
            return Err(IamError::invalid(
                "the dark palette cannot be removed and set in the same update",
            ));
        }

        Ok(Self::PortalThemesUpdate {
            theme_id,
            name,
            tokens,
            remove_dark_palette,
        })
    }

    pub fn portal_themes_activate(
        theme_id: Uuid,
        fill: &[(&str, &Value)],
    ) -> Result<Self, IamError> {
        let mut pages = Vec::with_capacity(fill.len());

        for (page_type, tree) in fill {
            let page_type = PortalPageType::parse(page_type)?;
            if pages.iter().any(|(known, _)| *known == page_type) {
                return Err(IamError::invalid("a page type is filled once"));
            }
            pages.push((page_type, PageTree::parse(tree)?));
        }

        Ok(Self::PortalThemesActivate {
            theme_id,
            fill: pages,
        })
    }

    pub fn realms_create(name: &str, display_name: Option<&str>) -> Result<Self, IamError> {
        Ok(Self::RealmsCreate {
            name: IamRealm::parse(name).map_err(|error| IamError::invalid(error.to_string()))?,
            display_name: display_name.map(DisplayName::parse).transpose()?.flatten(),
        })
    }

    pub fn kind(&self) -> IamOperationKind {
        match self {
            Self::ApplicationsList { .. } => IamOperationKind::ApplicationsList,
            Self::ApplicationsGet { .. } => IamOperationKind::ApplicationsGet,
            Self::AdminAccessIssue => IamOperationKind::AdminAccessIssue,
            Self::AdminUserIssue => IamOperationKind::AdminUserIssue,
            Self::RealmsCreate { .. } => IamOperationKind::RealmsCreate,
            Self::UsersList { .. } => IamOperationKind::UsersList,
            Self::UsersGet { .. } => IamOperationKind::UsersGet,
            Self::UsersCreate { .. } => IamOperationKind::UsersCreate,
            Self::UsersSetEnabled { .. } => IamOperationKind::UsersSetEnabled,
            Self::UsersResetPassword { .. } => IamOperationKind::UsersResetPassword,
            Self::UsersUnlock { .. } => IamOperationKind::UsersUnlock,
            Self::UsersRevokeSessions { .. } => IamOperationKind::UsersRevokeSessions,
            Self::UsersDelete { .. } => IamOperationKind::UsersDelete,
            Self::ApplicationsCreate { .. } => IamOperationKind::ApplicationsCreate,
            Self::ApplicationsUpdate { .. } => IamOperationKind::ApplicationsUpdate,
            Self::ApplicationsDelete { .. } => IamOperationKind::ApplicationsDelete,
            Self::ApplicationsRevealSecret { .. } => IamOperationKind::ApplicationsRevealSecret,
            Self::RolesList { .. } => IamOperationKind::RolesList,
            Self::RolesGet { .. } => IamOperationKind::RolesGet,
            Self::RolesCreate { .. } => IamOperationKind::RolesCreate,
            Self::RolesUpdate { .. } => IamOperationKind::RolesUpdate,
            Self::RolesDelete { .. } => IamOperationKind::RolesDelete,
            Self::OrganisationsList { .. } => IamOperationKind::OrganisationsList,
            Self::OrganisationsGet { .. } => IamOperationKind::OrganisationsGet,
            Self::OrganisationsCreate { .. } => IamOperationKind::OrganisationsCreate,
            Self::OrganisationsUpdate { .. } => IamOperationKind::OrganisationsUpdate,
            Self::OrganisationsDelete { .. } => IamOperationKind::OrganisationsDelete,
            Self::EmailTemplatesList { .. } => IamOperationKind::EmailTemplatesList,
            Self::EmailTemplatesGet { .. } => IamOperationKind::EmailTemplatesGet,
            Self::EmailTemplatesVariables { .. } => IamOperationKind::EmailTemplatesVariables,
            Self::EmailTemplatesExport { .. } => IamOperationKind::EmailTemplatesExport,
            Self::EmailTemplatesCreate { .. } => IamOperationKind::EmailTemplatesCreate,
            Self::EmailTemplatesRename { .. } => IamOperationKind::EmailTemplatesRename,
            Self::EmailTemplatesUpdate { .. } => IamOperationKind::EmailTemplatesUpdate,
            Self::EmailTemplatesDelete { .. } => IamOperationKind::EmailTemplatesDelete,
            Self::PortalPagesGet { .. } => IamOperationKind::PortalPagesGet,
            Self::PortalPagesPut { .. } => IamOperationKind::PortalPagesPut,
            Self::PortalThemesList => IamOperationKind::PortalThemesList,
            Self::PortalThemesGet { .. } => IamOperationKind::PortalThemesGet,
            Self::PortalThemesCreate { .. } => IamOperationKind::PortalThemesCreate,
            Self::PortalThemesUpdate { .. } => IamOperationKind::PortalThemesUpdate,
            Self::PortalThemesDelete { .. } => IamOperationKind::PortalThemesDelete,
            Self::PortalThemesActivate { .. } => IamOperationKind::PortalThemesActivate,
            Self::PortalThemesDeactivate => IamOperationKind::PortalThemesDeactivate,
        }
    }

    pub fn check_realm(&self, realm: &str) -> Result<(), IamError> {
        match self {
            Self::AdminAccessIssue | Self::AdminUserIssue if realm != ADMIN_ACCESS_REALM => {
                Err(IamError::invalid(format!(
                    "admin access is issued in the realm '{ADMIN_ACCESS_REALM}' only"
                )))
            }
            Self::RealmsCreate { .. } if realm != ADMIN_ACCESS_REALM => Err(IamError::invalid(
                format!("a realm is created from the realm '{ADMIN_ACCESS_REALM}' only"),
            )),
            _ => Ok(()),
        }
    }

    pub fn access(&self) -> IamAccess {
        self.kind().access()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_without_parameters_takes_the_first_page_of_25() {
        let operation = IamOperation::applications_list(None, None, None).unwrap();

        assert_eq!(
            operation,
            IamOperation::ApplicationsList {
                page: Page::first(),
                limit: PageSize::parse(25).unwrap(),
                search: None,
            }
        );
    }

    #[test]
    fn a_page_holds_between_one_and_fifty_objects() {
        assert!(PageSize::parse(1).is_ok());
        assert!(PageSize::parse(50).is_ok());
        assert!(PageSize::parse(0).is_err());
        assert!(PageSize::parse(51).is_err());
        assert!(IamOperation::applications_list(None, Some(51), None).is_err());
    }

    #[test]
    fn pages_start_at_one() {
        assert!(Page::parse(0).is_err());
        assert_eq!(Page::parse(3).unwrap().value(), 3);
        assert!(IamOperation::applications_list(Some(0), None, None).is_err());
    }

    #[test]
    fn a_blank_search_is_no_search_and_a_term_is_trimmed() {
        assert_eq!(SearchTerm::parse("   ").unwrap(), None);
        assert_eq!(
            SearchTerm::parse("  alice ").unwrap().unwrap().as_str(),
            "alice"
        );
        assert!(matches!(
            IamOperation::applications_list(None, None, Some("")).unwrap(),
            IamOperation::ApplicationsList { search: None, .. }
        ));
    }

    #[test]
    fn a_search_is_bounded_and_holds_no_control_characters() {
        assert!(SearchTerm::parse(&"a".repeat(MAX_SEARCH_CHARS)).is_ok());
        assert!(SearchTerm::parse(&"a".repeat(MAX_SEARCH_CHARS + 1)).is_err());
        assert!(SearchTerm::parse("a\nb").is_err());
    }

    #[test]
    fn every_named_operation_reads_for_now() {
        let id = Uuid::nil();

        assert_eq!(
            IamOperation::applications_list(None, None, None)
                .unwrap()
                .access(),
            IamAccess::Read
        );
        assert_eq!(
            IamOperation::ApplicationsGet { id }.access(),
            IamAccess::Read
        );
    }

    #[test]
    fn issuing_admin_access_writes_and_takes_no_parameters() {
        assert_eq!(
            IamOperationKind::parse("admin_access.issue"),
            Some(IamOperationKind::AdminAccessIssue)
        );
        assert_eq!(
            IamOperationKind::AdminAccessIssue.as_str(),
            "admin_access.issue"
        );
        assert_eq!(IamOperation::AdminAccessIssue.access(), IamAccess::Write);
        assert_eq!(
            IamOperation::AdminAccessIssue.kind(),
            IamOperationKind::AdminAccessIssue
        );
    }

    #[test]
    fn every_kind_is_listed_once_and_reads_back_from_its_name() {
        for kind in IamOperationKind::ALL {
            assert_eq!(IamOperationKind::parse(kind.as_str()), Some(kind));
            let exhaustive = match kind {
                IamOperationKind::ApplicationsList
                | IamOperationKind::ApplicationsGet
                | IamOperationKind::AdminAccessIssue
                | IamOperationKind::AdminUserIssue
                | IamOperationKind::RealmsCreate
                | IamOperationKind::UsersList
                | IamOperationKind::UsersGet
                | IamOperationKind::UsersCreate
                | IamOperationKind::UsersSetEnabled
                | IamOperationKind::UsersResetPassword
                | IamOperationKind::UsersUnlock
                | IamOperationKind::UsersRevokeSessions
                | IamOperationKind::UsersDelete
                | IamOperationKind::ApplicationsCreate
                | IamOperationKind::ApplicationsUpdate
                | IamOperationKind::ApplicationsDelete
                | IamOperationKind::ApplicationsRevealSecret
                | IamOperationKind::RolesList
                | IamOperationKind::RolesGet
                | IamOperationKind::RolesCreate
                | IamOperationKind::RolesUpdate
                | IamOperationKind::RolesDelete
                | IamOperationKind::OrganisationsList
                | IamOperationKind::OrganisationsGet
                | IamOperationKind::OrganisationsCreate
                | IamOperationKind::OrganisationsUpdate
                | IamOperationKind::OrganisationsDelete
                | IamOperationKind::EmailTemplatesList
                | IamOperationKind::EmailTemplatesGet
                | IamOperationKind::EmailTemplatesVariables
                | IamOperationKind::EmailTemplatesExport
                | IamOperationKind::EmailTemplatesCreate
                | IamOperationKind::EmailTemplatesRename
                | IamOperationKind::EmailTemplatesUpdate
                | IamOperationKind::EmailTemplatesDelete
                | IamOperationKind::PortalPagesGet
                | IamOperationKind::PortalPagesPut
                | IamOperationKind::PortalThemesList
                | IamOperationKind::PortalThemesGet
                | IamOperationKind::PortalThemesCreate
                | IamOperationKind::PortalThemesUpdate
                | IamOperationKind::PortalThemesDelete
                | IamOperationKind::PortalThemesActivate
                | IamOperationKind::PortalThemesDeactivate => kind,
            };
            assert_eq!(
                IamOperationKind::ALL
                    .iter()
                    .filter(|k| **k == exhaustive)
                    .count(),
                1
            );
        }
    }

    #[test]
    fn issuing_an_admin_user_writes_in_master_only() {
        assert_eq!(
            IamOperationKind::parse("admin_user.issue"),
            Some(IamOperationKind::AdminUserIssue)
        );
        assert_eq!(
            IamOperationKind::AdminUserIssue.as_str(),
            "admin_user.issue"
        );
        assert_eq!(IamOperation::AdminUserIssue.access(), IamAccess::Write);
        assert!(IamOperation::AdminUserIssue.check_realm("master").is_ok());
        assert!(
            IamOperation::AdminUserIssue
                .check_realm("customers")
                .is_err()
        );
    }

    #[test]
    fn spec_realms_create_r2_creating_a_realm_writes_in_master_only() {
        let operation = IamOperation::realms_create("partners", Some("  Acme  ")).unwrap();

        assert_eq!(
            IamOperationKind::parse("realms.create"),
            Some(IamOperationKind::RealmsCreate)
        );
        assert_eq!(IamOperationKind::RealmsCreate.as_str(), "realms.create");
        assert_eq!(operation.access(), IamAccess::Write);
        assert_eq!(operation.kind(), IamOperationKind::RealmsCreate);
        assert!(operation.check_realm("master").is_ok());
        assert!(operation.check_realm("customers").is_err());
    }

    #[test]
    fn spec_realms_create_r3_a_realm_name_follows_the_realm_rules() {
        assert!(IamOperation::realms_create("a-b_9", None).is_ok());
        assert!(IamOperation::realms_create("", None).is_err());
        assert!(IamOperation::realms_create("a/b", None).is_err());
        assert!(IamOperation::realms_create(&"a".repeat(101), None).is_err());
    }

    #[test]
    fn spec_realms_create_r3_a_display_name_is_trimmed_bounded_and_blank_means_none() {
        assert_eq!(DisplayName::parse("  \t ").unwrap(), None);
        assert_eq!(
            DisplayName::parse(" Acme Santé ")
                .unwrap()
                .unwrap()
                .as_str(),
            "Acme Santé"
        );
        assert!(DisplayName::parse(&"é".repeat(MAX_DISPLAY_NAME_CHARS)).is_ok());
        assert!(DisplayName::parse(&"a".repeat(MAX_DISPLAY_NAME_CHARS + 1)).is_err());
        assert!(DisplayName::parse("a\nb").is_err());
        assert!(matches!(
            IamOperation::realms_create("x", Some(" ")).unwrap(),
            IamOperation::RealmsCreate {
                display_name: None,
                ..
            }
        ));
    }

    #[test]
    fn admin_access_is_issued_in_master_only() {
        assert!(IamOperation::AdminAccessIssue.check_realm("master").is_ok());
        assert!(
            IamOperation::AdminAccessIssue
                .check_realm("customers")
                .is_err()
        );
        assert!(
            IamOperation::applications_list(None, None, None)
                .unwrap()
                .check_realm("customers")
                .is_ok()
        );
    }

    #[test]
    fn a_kind_round_trips_through_its_name() {
        for kind in [
            IamOperationKind::ApplicationsList,
            IamOperationKind::ApplicationsGet,
            IamOperationKind::AdminAccessIssue,
        ] {
            assert_eq!(IamOperationKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(IamOperationKind::parse("applications.remove"), None);
        assert_eq!(IamOperationKind::parse("/realms/master/clients"), None);
    }

    #[test]
    fn spec_iam_users_a_list_defaults_to_the_first_page_of_25() {
        assert_eq!(
            IamOperation::users_list(None, None, None).unwrap(),
            IamOperation::UsersList {
                page: Page::first(),
                limit: PageSize::parse(25).unwrap(),
                search: None,
            }
        );
        assert!(IamOperation::users_list(None, Some(51), None).is_err());
        assert!(IamOperation::users_list(Some(0), None, None).is_err());
        assert!(IamOperation::users_list(None, None, Some("a\nb")).is_err());
    }

    #[test]
    fn spec_iam_users_4_two_users_operations_read_and_six_write() {
        let id = Uuid::nil();
        let operations = [
            IamOperation::users_list(None, None, None).unwrap(),
            IamOperation::UsersGet { id },
            IamOperation::users_create("a@b.test", None, None).unwrap(),
            IamOperation::UsersSetEnabled { id, enabled: true },
            IamOperation::UsersResetPassword { id },
            IamOperation::UsersUnlock { id },
            IamOperation::UsersRevokeSessions { id },
            IamOperation::UsersDelete { id },
        ];
        let reads: Vec<_> = operations
            .iter()
            .filter(|operation| operation.access() == IamAccess::Read)
            .map(|operation| operation.kind().as_str())
            .collect();

        assert_eq!(reads, ["users.list", "users.get"]);
        for operation in &operations {
            assert_eq!(operation.access(), operation.kind().access());
            assert!(operation.check_realm("customers").is_ok());
            assert_eq!(
                IamOperationKind::parse(operation.kind().as_str()),
                Some(operation.kind())
            );
        }
    }

    #[test]
    fn spec_iam_users_create_bounds_the_email_and_names() {
        let operation = IamOperation::users_create(" a@b.test ", Some(" Al "), Some(" ")).unwrap();

        assert_eq!(
            operation,
            IamOperation::UsersCreate {
                email: UserEmail::parse("a@b.test").unwrap(),
                firstname: PersonName::parse("Al").unwrap(),
                lastname: None,
            }
        );
        assert!(IamOperation::users_create("", None, None).is_err());
        assert!(IamOperation::users_create("a\n@b.test", None, None).is_err());
        assert!(IamOperation::users_create(&"a".repeat(255), None, None).is_err());
        assert!(IamOperation::users_create("a@b.test", Some(&"a".repeat(101)), None).is_err());
        assert!(IamOperation::users_create("a@b.test", None, Some("a\tb")).is_err());
    }

    fn create(
        name: &str,
        kind: ApplicationKind,
        client_id: &str,
        redirects: Option<&[&str]>,
        origins: Option<&[&str]>,
    ) -> Result<IamOperation, IamError> {
        IamOperation::applications_create(name, kind, client_id, redirects, origins)
    }

    #[test]
    fn spec_iam_applications_3_create_update_and_delete_write_and_list_and_get_read() {
        let id = Uuid::nil();
        let operations = [
            create(
                "App",
                ApplicationKind::Spa,
                "app",
                Some(&["https://a.test/cb"]),
                None,
            )
            .unwrap(),
            IamOperation::applications_update(
                id,
                ApplicationUpdateInput {
                    name: Some("B"),
                    ..Default::default()
                },
            )
            .unwrap(),
            IamOperation::ApplicationsDelete { id },
        ];
        let names: Vec<_> = operations
            .iter()
            .map(|operation| operation.kind().as_str())
            .collect();

        assert_eq!(
            names,
            [
                "applications.create",
                "applications.update",
                "applications.delete"
            ]
        );
        for operation in &operations {
            assert_eq!(operation.access(), IamAccess::Write);
            assert_eq!(operation.kind().access(), IamAccess::Write);
            assert!(operation.check_realm("customers").is_ok());
            assert_eq!(
                IamOperationKind::parse(operation.kind().as_str()),
                Some(operation.kind())
            );
        }
        assert_eq!(IamOperationKind::ApplicationsList.access(), IamAccess::Read);
        assert_eq!(IamOperationKind::ApplicationsGet.access(), IamAccess::Read);
    }

    #[test]
    fn spec_iam_applications_2_the_given_client_id_is_kept_as_is() {
        let operation = create("App", ApplicationKind::M2m, "my_app-1", None, None).unwrap();

        assert!(matches!(
            operation,
            IamOperation::ApplicationsCreate { ref client_id, .. } if client_id.as_str() == "my_app-1"
        ));
    }

    #[test]
    fn spec_iam_applications_1_a_missing_client_id_is_refused() {
        for blank in ["", "   "] {
            assert!(create("App", ApplicationKind::M2m, blank, None, None).is_err());
        }
    }

    #[test]
    fn spec_iam_applications_1_an_invalid_client_id_is_refused() {
        for bad in ["-a", "_a", "A", "a b", "a/b", "é", &"a".repeat(64)] {
            assert!(
                create("App", ApplicationKind::M2m, bad, None, None).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn spec_iam_applications_1_a_client_id_follows_its_pattern() {
        assert!(ClientId::parse("a").is_ok());
        assert!(ClientId::parse("0-a_b").is_ok());
        assert!(ClientId::parse(&"a".repeat(63)).is_ok());
        assert!(ClientId::parse(&"a".repeat(64)).is_err());
        for bad in ["", "-a", "_a", "A", "a b", "a/b", "é"] {
            assert!(ClientId::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn spec_iam_applications_1_a_name_is_trimmed_bounded_and_holds_no_control_character() {
        assert_eq!(ApplicationName::parse(" App ").unwrap().as_str(), "App");
        assert!(ApplicationName::parse(&"é".repeat(100)).is_ok());
        assert!(ApplicationName::parse(&"a".repeat(101)).is_err());
        assert!(ApplicationName::parse("  ").is_err());
        assert!(ApplicationName::parse("a\nb").is_err());
    }

    #[test]
    fn spec_iam_applications_1_a_kind_is_one_of_four() {
        for kind in ["spa", "native", "web", "m2m"] {
            assert_eq!(ApplicationKind::parse(kind).unwrap().as_str(), kind);
        }
        assert!(ApplicationKind::parse("mcp").is_err());
        assert!(ApplicationKind::parse("SPA").is_err());
    }

    #[test]
    fn spec_iam_applications_1_redirect_uris_are_absolute_without_fragment() {
        for good in [
            "https://app.test/cb",
            "https://app.test:8443/cb?x=1",
            "http://localhost/cb",
            "http://localhost:3000/cb",
            "http://127.0.0.1:8080/cb",
            "http://[::1]:8080/cb",
        ] {
            assert!(RedirectUri::parse(good, false).is_ok(), "{good}");
        }
        for bad in [
            "",
            "app.test/cb",
            "/cb",
            "https://app.test/cb#frag",
            "http://app.test/cb",
            "https://",
            "https:///cb",
            "https://a@b.test/cb",
            "https://app.test:99999/cb",
            "https://app.test/c\nb",
            "https://app test/cb",
            "javascript:alert(1)",
            "myapp://cb",
        ] {
            assert!(RedirectUri::parse(bad, false).is_err(), "{bad}");
        }
        assert!(RedirectUri::parse("myapp://cb", true).is_ok());
        assert!(RedirectUri::parse("com.acme.app:/cb", true).is_ok());
        assert!(RedirectUri::parse("javascript:alert(1)", true).is_err());
        assert!(RedirectUri::parse("myapp:", true).is_err());
        assert!(
            RedirectUri::parse(&format!("https://a.test/{}", "a".repeat(2048)), false).is_err()
        );
    }

    #[test]
    fn spec_iam_applications_1_a_web_origin_is_scheme_host_and_port_only() {
        for good in [
            "https://app.test",
            "http://localhost:3000",
            "https://a.b.test:8443",
        ] {
            assert!(WebOrigin::parse(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "app.test",
            "https://app.test/",
            "https://app.test/cb",
            "https://app.test?x=1",
            "https://app.test#x",
            "myapp://app.test",
            "https://",
            "https://app.test:",
            "https://a@app.test",
        ] {
            assert!(WebOrigin::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn spec_iam_applications_1_redirect_uris_are_optional_for_spa_native_and_web_and_refused_by_m2m()
     {
        for kind in [
            ApplicationKind::Spa,
            ApplicationKind::Native,
            ApplicationKind::Web,
        ] {
            assert!(create("A", kind, "app", None, None).is_ok());
            assert!(create("A", kind, "app", Some(&[]), None).is_ok());
            assert!(create("A", kind, "app", Some(&["https://a.test/cb"]), None).is_ok());
        }
        assert!(create("A", ApplicationKind::M2m, "app", None, None).is_ok());
        assert!(create("A", ApplicationKind::M2m, "app", Some(&[]), None).is_ok());
        assert!(
            create(
                "A",
                ApplicationKind::M2m,
                "app",
                Some(&["https://a.test/cb"]),
                None
            )
            .is_err()
        );
        assert!(
            create(
                "A",
                ApplicationKind::M2m,
                "app",
                None,
                Some(&["https://a.test"])
            )
            .is_err()
        );
    }

    #[test]
    fn spec_iam_applications_1_a_custom_scheme_is_for_native_only() {
        assert!(
            create(
                "A",
                ApplicationKind::Native,
                "app",
                Some(&["myapp://cb"]),
                None
            )
            .is_ok()
        );
        assert!(
            create(
                "A",
                ApplicationKind::Spa,
                "app",
                Some(&["myapp://cb"]),
                None
            )
            .is_err()
        );
        assert!(
            create(
                "A",
                ApplicationKind::Web,
                "app",
                Some(&["myapp://cb"]),
                None
            )
            .is_err()
        );
    }

    #[test]
    fn spec_iam_applications_1_lists_hold_at_most_ten_and_repeats_collapse() {
        let eleven: Vec<String> = (0..11).map(|i| format!("https://a{i}.test/cb")).collect();
        let eleven: Vec<&str> = eleven.iter().map(String::as_str).collect();
        let ten = &eleven[..10];

        assert!(create("A", ApplicationKind::Web, "app", Some(ten), None).is_ok());
        assert!(create("A", ApplicationKind::Web, "app", Some(&eleven), None).is_err());
        assert!(
            create(
                "A",
                ApplicationKind::Web,
                "app",
                Some(&["https://a.test/cb"]),
                Some(&["https://a.test"; 11])
            )
            .is_err()
        );
        match create(
            "A",
            ApplicationKind::Web,
            "app",
            Some(&["https://a.test/cb", "https://a.test/cb"]),
            None,
        )
        .unwrap()
        {
            IamOperation::ApplicationsCreate { redirect_uris, .. } => {
                assert_eq!(redirect_uris.len(), 1)
            }
            _ => unreachable!(),
        }
    }

    fn update(input: ApplicationUpdateInput<'_>) -> Result<IamOperation, IamError> {
        IamOperation::applications_update(Uuid::nil(), input)
    }

    fn entry(value: &str, enabled: bool) -> RedirectEntryInput<'_> {
        RedirectEntryInput { value, enabled }
    }

    #[test]
    fn spec_iam_applications_1_an_update_needs_a_field_and_a_list_replaces_the_set() {
        let id = Uuid::nil();

        assert!(update(ApplicationUpdateInput::default()).is_err());
        assert!(
            update(ApplicationUpdateInput {
                enabled: Some(false),
                ..Default::default()
            })
            .is_ok()
        );
        assert!(
            update(ApplicationUpdateInput {
                name: Some(" "),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            update(ApplicationUpdateInput {
                redirect_uris: Some(&[entry("nope", true)]),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            update(ApplicationUpdateInput {
                web_origins: Some(&["x"]),
                ..Default::default()
            })
            .is_err()
        );
        let empty = update(ApplicationUpdateInput {
            redirect_uris: Some(&[]),
            ..Default::default()
        })
        .unwrap();
        assert!(matches!(
            empty,
            IamOperation::ApplicationsUpdate {
                id: found,
                redirect_uris: Some(ref uris),
                name: None,
                web_origins: None,
                ..
            } if found == id && uris.is_empty()
        ));
    }

    #[test]
    fn spec_iam_application_detail_1_each_new_update_field_is_accepted_alone() {
        let ok = |input: ApplicationUpdateInput<'_>| assert!(update(input).is_ok());

        ok(ApplicationUpdateInput {
            consent_required: Some(true),
            ..Default::default()
        });
        ok(ApplicationUpdateInput {
            require_pkce: Some(false),
            ..Default::default()
        });
        ok(ApplicationUpdateInput {
            direct_access_grants_enabled: Some(true),
            ..Default::default()
        });
        ok(ApplicationUpdateInput {
            oauth_device_code_grant_enabled: Some(true),
            ..Default::default()
        });
        ok(ApplicationUpdateInput {
            access_token_lifetime: Some(Some(1)),
            refresh_token_lifetime: Some(Some(MAX_TOKEN_LIFETIME_SECONDS)),
            id_token_lifetime: Some(None),
            temporary_token_lifetime: Some(Some(60)),
            ..Default::default()
        });
        ok(ApplicationUpdateInput {
            backchannel_logout_uri: Some(Some("https://app.acme.test/logout")),
            ..Default::default()
        });
        ok(ApplicationUpdateInput {
            backchannel_logout_uri: Some(Some("http://localhost:3000/logout")),
            ..Default::default()
        });
        ok(ApplicationUpdateInput {
            backchannel_logout_uri: Some(None),
            ..Default::default()
        });
        ok(ApplicationUpdateInput {
            backchannel_logout_session_required: Some(true),
            ..Default::default()
        });
        ok(ApplicationUpdateInput {
            post_logout_redirect_uris: Some(&[entry("https://a.test/bye", false)]),
            ..Default::default()
        });
    }

    #[test]
    fn spec_iam_application_detail_1_a_lifetime_is_one_to_2592000_seconds_or_a_clear() {
        for bad in [0, -1, MAX_TOKEN_LIFETIME_SECONDS + 1, i64::MAX] {
            assert!(TokenLifetime::parse(bad).is_err(), "{bad}");
            assert!(
                update(ApplicationUpdateInput {
                    temporary_token_lifetime: Some(Some(bad)),
                    ..Default::default()
                })
                .is_err(),
                "{bad}"
            );
        }
        assert_eq!(TokenLifetime::parse(1).unwrap().seconds(), 1);
        let cleared = update(ApplicationUpdateInput {
            access_token_lifetime: Some(None),
            ..Default::default()
        })
        .unwrap();
        assert!(matches!(
            cleared,
            IamOperation::ApplicationsUpdate {
                access_token_lifetime: Some(Setting::Clear),
                ..
            }
        ));
    }

    #[test]
    fn spec_iam_application_detail_1_a_backchannel_logout_uri_is_absolute_https_or_loopback_http() {
        for bad in [
            "",
            "http://app.acme.test/logout",
            "ftp://app.acme.test/logout",
            "com.acme:/logout",
            "/logout",
            "https://app.acme.test/logout#frag",
            "https://app.acme test/logout",
            "javascript:alert(1)",
        ] {
            assert!(BackchannelLogoutUri::parse(bad).is_err(), "{bad}");
        }
        let long = format!(
            "https://a.test/{}",
            "x".repeat(MAX_BACKCHANNEL_LOGOUT_URI_CHARS)
        );
        assert!(BackchannelLogoutUri::parse(&long).is_err());
        for good in [
            "https://app.acme.test/logout",
            "http://localhost:3000/logout",
            "http://127.0.0.1/logout",
        ] {
            assert!(BackchannelLogoutUri::parse(good).is_ok(), "{good}");
        }
    }

    #[test]
    fn spec_iam_application_detail_1_lists_hold_at_most_ten_and_repeats_collapse_by_value() {
        let many: Vec<String> = (0..=MAX_REDIRECT_URIS)
            .map(|i| format!("https://a{i}.test/cb"))
            .collect();
        let entries: Vec<RedirectEntryInput<'_>> =
            many.iter().map(|value| entry(value, true)).collect();
        let origins: Vec<String> = (0..=MAX_WEB_ORIGINS)
            .map(|i| format!("https://a{i}.test"))
            .collect();
        let origin_refs: Vec<&str> = origins.iter().map(String::as_str).collect();

        assert!(
            update(ApplicationUpdateInput {
                redirect_uris: Some(&entries),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            update(ApplicationUpdateInput {
                post_logout_redirect_uris: Some(&entries),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            update(ApplicationUpdateInput {
                web_origins: Some(&origin_refs),
                ..Default::default()
            })
            .is_err()
        );
        let collapsed = update(ApplicationUpdateInput {
            redirect_uris: Some(&[
                entry("https://a.test/cb", true),
                entry("https://a.test/cb", false),
            ]),
            ..Default::default()
        })
        .unwrap();
        let IamOperation::ApplicationsUpdate {
            redirect_uris: Some(uris),
            ..
        } = collapsed
        else {
            panic!("an update");
        };
        assert_eq!(uris.len(), 1);
        assert!(uris[0].enabled);
    }

    #[test]
    fn spec_iam_application_detail_2_reveal_secret_is_a_write_named_by_its_type() {
        let id = Uuid::nil();
        let operation = IamOperation::ApplicationsRevealSecret { id };

        assert_eq!(
            IamOperationKind::parse("applications.reveal_secret"),
            Some(IamOperationKind::ApplicationsRevealSecret)
        );
        assert_eq!(
            IamOperationKind::ApplicationsRevealSecret.as_str(),
            "applications.reveal_secret"
        );
        assert_eq!(operation.kind(), IamOperationKind::ApplicationsRevealSecret);
        assert_eq!(operation.access(), IamAccess::Write);
        assert!(operation.check_realm("customers").is_ok());
        assert!(IamOperationKind::ALL.contains(&IamOperationKind::ApplicationsRevealSecret));
    }

    fn role_update(input: RoleUpdateInput<'_>) -> Result<IamOperation, IamError> {
        IamOperation::roles_update(Uuid::nil(), input)
    }

    #[test]
    fn spec_iam_roles_3_list_and_get_read_and_create_update_and_delete_write() {
        let id = Uuid::nil();
        let operations = [
            IamOperation::roles_list(None, None, None).unwrap(),
            IamOperation::RolesGet { id },
            IamOperation::roles_create("Auditor", None, None).unwrap(),
            role_update(RoleUpdateInput {
                require_mfa: Some(true),
                ..Default::default()
            })
            .unwrap(),
            IamOperation::RolesDelete { id },
        ];
        let expected = [
            ("roles.list", IamAccess::Read),
            ("roles.get", IamAccess::Read),
            ("roles.create", IamAccess::Write),
            ("roles.update", IamAccess::Write),
            ("roles.delete", IamAccess::Write),
        ];

        for (operation, (name, access)) in operations.iter().zip(expected) {
            assert_eq!(operation.kind().as_str(), name);
            assert_eq!(operation.access(), access);
            assert_eq!(operation.kind().access(), access);
            assert_eq!(IamOperationKind::parse(name), Some(operation.kind()));
            assert!(IamOperationKind::ALL.contains(&operation.kind()));
            assert!(operation.check_realm("customers").is_ok());
        }
    }

    #[test]
    fn spec_iam_roles_1_a_roles_list_defaults_and_is_bounded_like_the_others() {
        assert_eq!(
            IamOperation::roles_list(None, None, None).unwrap(),
            IamOperation::RolesList {
                page: Page::first(),
                limit: PageSize::parse(25).unwrap(),
                search: None,
            }
        );
        assert!(IamOperation::roles_list(Some(0), None, None).is_err());
        assert!(IamOperation::roles_list(None, Some(51), None).is_err());
        assert!(IamOperation::roles_list(None, None, Some("a\nb")).is_err());
    }

    #[test]
    fn spec_iam_roles_1_a_role_name_is_trimmed_bounded_and_holds_no_control_character() {
        assert_eq!(RoleName::parse("  Auditor ").unwrap().as_str(), "Auditor");
        assert!(RoleName::parse(&"é".repeat(MAX_ROLE_NAME_CHARS)).is_ok());
        assert!(RoleName::parse(&"a".repeat(MAX_ROLE_NAME_CHARS + 1)).is_err());
        assert!(RoleName::parse("").is_err());
        assert!(RoleName::parse("  \t ").is_err());
        assert!(RoleName::parse("a\nb").is_err());
        assert!(IamOperation::roles_create(" ", None, None).is_err());
    }

    #[test]
    fn spec_iam_roles_1_a_role_description_is_bounded_and_holds_no_control_character() {
        assert!(RoleDescription::parse("").is_ok());
        assert_eq!(RoleDescription::parse("Reads").unwrap().as_str(), "Reads");
        assert!(RoleDescription::parse(&"é".repeat(MAX_ROLE_DESCRIPTION_CHARS)).is_ok());
        assert!(RoleDescription::parse(&"a".repeat(MAX_ROLE_DESCRIPTION_CHARS + 1)).is_err());
        assert!(RoleDescription::parse("a\tb").is_err());
        assert!(
            IamOperation::roles_create(
                "R",
                Some(&"a".repeat(MAX_ROLE_DESCRIPTION_CHARS + 1)),
                None
            )
            .is_err()
        );
    }

    #[test]
    fn spec_iam_roles_1_a_permission_is_one_to_64_characters_of_a_small_alphabet() {
        for valid in [
            "read",
            "users:read",
            "a.b-c_d:E9",
            &"a".repeat(MAX_PERMISSION_CHARS),
        ] {
            assert_eq!(Permission::parse(valid).unwrap().as_str(), valid);
        }
        for invalid in [
            "",
            " read",
            "read ",
            "a b",
            "a/b",
            "é",
            "a\nb",
            &"a".repeat(MAX_PERMISSION_CHARS + 1),
        ] {
            assert!(Permission::parse(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn spec_iam_roles_1_permissions_hold_at_most_100_and_repeats_collapse() {
        let hundred: Vec<String> = (0..100).map(|i| format!("p{i}")).collect();
        let hundred: Vec<&str> = hundred.iter().map(String::as_str).collect();
        let mut many = hundred.clone();
        many.push("extra");

        assert!(IamOperation::roles_create("R", None, Some(&hundred)).is_ok());
        assert!(IamOperation::roles_create("R", None, Some(&many)).is_err());
        assert!(IamOperation::roles_create("R", None, Some(&["bad perm"])).is_err());

        let IamOperation::RolesCreate { permissions, .. } =
            IamOperation::roles_create("R", None, Some(&["a", "b", "a"])).unwrap()
        else {
            panic!("a create");
        };
        let kept: Vec<_> = permissions.iter().map(Permission::as_str).collect();
        assert_eq!(kept, ["a", "b"]);

        let IamOperation::RolesCreate { permissions, .. } =
            IamOperation::roles_create("R", None, None).unwrap()
        else {
            panic!("a create");
        };
        assert!(permissions.is_empty());
    }

    #[test]
    fn spec_iam_roles_1_an_update_needs_a_field_and_a_null_description_clears() {
        assert!(role_update(RoleUpdateInput::default()).is_err());
        assert!(
            role_update(RoleUpdateInput {
                permissions: Some(&[]),
                ..Default::default()
            })
            .is_ok()
        );
        assert!(
            role_update(RoleUpdateInput {
                name: Some(" "),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            role_update(RoleUpdateInput {
                permissions: Some(&["a b"]),
                ..Default::default()
            })
            .is_err()
        );

        let IamOperation::RolesUpdate {
            name,
            description,
            require_mfa,
            permissions,
            ..
        } = role_update(RoleUpdateInput {
            description: Some(None),
            ..Default::default()
        })
        .unwrap()
        else {
            panic!("an update");
        };
        assert_eq!(name, None);
        assert_eq!(description, Some(Setting::Clear));
        assert_eq!(require_mfa, None);
        assert_eq!(permissions, None);

        let IamOperation::RolesUpdate { description, .. } = role_update(RoleUpdateInput {
            description: Some(Some("Reads")),
            ..Default::default()
        })
        .unwrap() else {
            panic!("an update");
        };
        assert_eq!(
            description,
            Some(Setting::Set(RoleDescription::parse("Reads").unwrap()))
        );
    }

    #[test]
    fn spec_iam_email_templates_3_four_operations_read_and_three_write() {
        let id = Uuid::nil();
        let operations = [
            IamOperation::email_templates_list(None, None, None, None).unwrap(),
            IamOperation::EmailTemplatesGet { id },
            IamOperation::email_templates_variables("magic_link").unwrap(),
            IamOperation::email_templates_export(id, "mjml").unwrap(),
            IamOperation::email_templates_create("Welcome", "magic_link", Some("<mjml/>"), None)
                .unwrap(),
            IamOperation::email_templates_rename(id, "Welcome").unwrap(),
            IamOperation::email_templates_update(id, None, &serde_json::json!({})).unwrap(),
            IamOperation::EmailTemplatesDelete { id },
        ];
        let expected = [
            ("email_templates.list", IamAccess::Read),
            ("email_templates.get", IamAccess::Read),
            ("email_templates.variables", IamAccess::Read),
            ("email_templates.export", IamAccess::Read),
            ("email_templates.create", IamAccess::Write),
            ("email_templates.rename", IamAccess::Write),
            ("email_templates.update", IamAccess::Write),
            ("email_templates.delete", IamAccess::Write),
        ];

        for (operation, (name, access)) in operations.iter().zip(expected) {
            assert_eq!(operation.kind().as_str(), name);
            assert_eq!(operation.access(), access);
            assert_eq!(operation.kind().access(), access);
            assert_eq!(IamOperationKind::parse(name), Some(operation.kind()));
            assert!(IamOperationKind::ALL.contains(&operation.kind()));
            assert!(operation.check_realm("customers").is_ok());
        }
    }

    #[test]
    fn spec_iam_portal_pages_3_reads_read_and_writes_write() {
        let theme_id = Uuid::new_v4();
        let tree = serde_json::json!([]);
        let operations = [
            IamOperation::portal_pages_get(theme_id, "login").unwrap(),
            IamOperation::portal_pages_put(theme_id, "login", &tree).unwrap(),
            IamOperation::PortalThemesList,
            IamOperation::PortalThemesGet { theme_id },
            IamOperation::portal_themes_create("Noel", None, None).unwrap(),
            IamOperation::portal_themes_update(theme_id, Some("Noel"), None, None).unwrap(),
            IamOperation::PortalThemesDelete { theme_id },
            IamOperation::portal_themes_activate(theme_id, &[]).unwrap(),
            IamOperation::PortalThemesDeactivate,
        ];
        let expected = [
            ("portal_pages.get", IamAccess::Read),
            ("portal_pages.put", IamAccess::Write),
            ("portal_themes.list", IamAccess::Read),
            ("portal_themes.get", IamAccess::Read),
            ("portal_themes.create", IamAccess::Write),
            ("portal_themes.update", IamAccess::Write),
            ("portal_themes.delete", IamAccess::Write),
            ("portal_themes.activate", IamAccess::Write),
            ("portal_themes.deactivate", IamAccess::Write),
        ];

        for (operation, (name, access)) in operations.iter().zip(expected) {
            assert_eq!(operation.kind().as_str(), name);
            assert_eq!(operation.access(), access);
            assert_eq!(operation.kind().access(), access);
            assert_eq!(IamOperationKind::parse(name), Some(operation.kind()));
            assert!(IamOperationKind::ALL.contains(&operation.kind()));
            assert!(operation.check_realm("customers").is_ok());
        }
    }

    #[test]
    fn spec_themes_4_a_portal_pages_list_operation_no_longer_exists() {
        assert_eq!(IamOperationKind::parse("portal_pages.list"), None);
    }

    #[test]
    fn spec_themes_4_a_theme_name_is_trimmed_and_holds_one_to_eighty_characters() {
        assert_eq!(PortalThemeName::parse("  Noel ").unwrap().as_str(), "Noel");
        assert!(PortalThemeName::parse(&"a".repeat(80)).is_ok());
        assert!(PortalThemeName::parse(&"é".repeat(80)).is_ok());
        assert!(PortalThemeName::parse("").is_err());
        assert!(PortalThemeName::parse("   ").is_err());
        assert!(PortalThemeName::parse(&"a".repeat(81)).is_err());
        assert!(PortalThemeName::parse("a\nb").is_err());
        assert!(IamOperation::portal_themes_create("", None, None).is_err());
        assert!(IamOperation::portal_themes_create(&"a".repeat(81), None, None).is_err());
    }

    #[test]
    fn spec_themes_6_tokens_go_through_the_theme_tokens_parser() {
        let good = serde_json::json!({ "colors": { "primaryButton": "#222222" } });
        let bad_colour = serde_json::json!({ "colors": { "primaryButton": "red" } });
        let bad_key = serde_json::json!({ "colours": {} });

        assert!(IamOperation::portal_themes_create("N", Some(&good), None).is_ok());
        assert!(IamOperation::portal_themes_create("N", Some(&bad_colour), None).is_err());
        assert!(IamOperation::portal_themes_create("N", Some(&bad_key), None).is_err());
        assert!(IamOperation::portal_themes_update(Uuid::nil(), None, Some(&good), None).is_ok());
        assert!(
            IamOperation::portal_themes_update(Uuid::nil(), None, Some(&bad_colour), None).is_err()
        );
    }

    #[test]
    fn spec_themes_7_an_update_changes_something_and_never_removes_and_sets_the_dark_palette() {
        let id = Uuid::nil();
        let dark = serde_json::json!({ "darkColors": { "pageBackground": "#000000" } });
        let light = serde_json::json!({ "colors": { "pageBackground": "#ffffff" } });

        assert!(IamOperation::portal_themes_update(id, None, None, None).is_err());
        assert!(IamOperation::portal_themes_update(id, None, None, Some(true)).is_ok());
        assert!(IamOperation::portal_themes_update(id, None, Some(&dark), Some(true)).is_err());
        assert!(IamOperation::portal_themes_update(id, None, Some(&light), Some(true)).is_ok());
        assert!(IamOperation::portal_themes_update(id, None, Some(&dark), Some(false)).is_ok());
        assert!(IamOperation::portal_themes_update(id, Some(" "), None, None).is_err());
    }

    #[test]
    fn spec_themes_8_each_fill_tree_obeys_the_rules_of_a_put_tree() {
        let id = Uuid::nil();
        let tree = serde_json::json!([{ "type": "box" }]);
        let over = serde_json::json!(["a".repeat(MAX_PAGE_TREE_BYTES - 3)]);
        let object = serde_json::json!({});

        assert!(
            IamOperation::portal_themes_activate(id, &[("login", &tree), ("consent", &tree)])
                .is_ok()
        );
        assert!(IamOperation::portal_themes_activate(id, &[("nope", &tree)]).is_err());
        assert!(IamOperation::portal_themes_activate(id, &[("login", &object)]).is_err());
        assert!(IamOperation::portal_themes_activate(id, &[("login", &over)]).is_err());
        assert!(
            IamOperation::portal_themes_activate(id, &[("login", &tree), ("login", &tree)])
                .is_err()
        );
    }

    #[test]
    fn spec_iam_portal_pages_1_a_page_type_is_one_of_the_fourteen() {
        let names = [
            "login",
            "register",
            "totp",
            "forgot_password",
            "reset_password",
            "magic_link_request",
            "magic_link_verify",
            "verify_email",
            "email_verified",
            "totp_setup",
            "device_verify",
            "device_verified",
            "consent",
            "account_chooser",
        ];
        assert_eq!(PortalPageType::ALL.len(), names.len());
        for (page, name) in PortalPageType::ALL.iter().zip(names) {
            assert_eq!(page.as_str(), name);
            assert_eq!(PortalPageType::parse(name).unwrap(), *page);
        }
        assert!(PortalPageType::parse("Login").is_err());
        assert!(PortalPageType::parse("forgotPassword").is_err());
        assert!(PortalPageType::parse("").is_err());
        assert!(IamOperation::portal_pages_get(Uuid::nil(), "nope").is_err());
    }

    #[test]
    fn spec_iam_portal_pages_1_a_tree_is_an_array_of_at_most_128_kib() {
        assert!(PageTree::parse(&serde_json::json!([])).is_ok());
        assert!(PageTree::parse(&serde_json::json!([{ "type": "x" }])).is_ok());
        assert!(PageTree::parse(&serde_json::json!({})).is_err());
        assert!(PageTree::parse(&serde_json::json!("[]")).is_err());
        assert!(PageTree::parse(&Value::Null).is_err());

        let fits = serde_json::json!(["a".repeat(MAX_PAGE_TREE_BYTES - 4)]);
        assert_eq!(
            serde_json::to_vec(&fits).unwrap().len(),
            MAX_PAGE_TREE_BYTES
        );
        assert!(PageTree::parse(&fits).is_ok());
        let over = serde_json::json!(["a".repeat(MAX_PAGE_TREE_BYTES - 3)]);
        assert!(PageTree::parse(&over).is_err());
        assert!(IamOperation::portal_pages_put(Uuid::nil(), "login", &over).is_err());
        assert!(
            IamOperation::portal_pages_put(Uuid::nil(), "nope", &serde_json::json!([])).is_err()
        );
    }

    #[test]
    fn spec_iam_email_templates_1_a_list_defaults_and_filters_on_a_known_type() {
        assert_eq!(
            IamOperation::email_templates_list(None, None, None, None).unwrap(),
            IamOperation::EmailTemplatesList {
                page: Page::first(),
                limit: PageSize::parse(25).unwrap(),
                search: None,
                email_type: None,
            }
        );
        assert!(matches!(
            IamOperation::email_templates_list(Some(2), Some(50), Some(" a "), Some("magic_link"))
                .unwrap(),
            IamOperation::EmailTemplatesList {
                email_type: Some(EmailType::MagicLink),
                ..
            }
        ));
        assert!(IamOperation::email_templates_list(Some(0), None, None, None).is_err());
        assert!(IamOperation::email_templates_list(None, Some(51), None, None).is_err());
        assert!(IamOperation::email_templates_list(None, None, Some("a\nb"), None).is_err());
        assert!(IamOperation::email_templates_list(None, None, None, Some("welcome")).is_err());
    }

    #[test]
    fn spec_iam_email_templates_1_a_name_is_trimmed_bounded_and_holds_no_control_character() {
        assert_eq!(
            TemplateName::parse("  Welcome ").unwrap().as_str(),
            "Welcome"
        );
        assert!(TemplateName::parse(&"é".repeat(MAX_TEMPLATE_NAME_CHARS)).is_ok());
        assert!(TemplateName::parse(&"a".repeat(MAX_TEMPLATE_NAME_CHARS + 1)).is_err());
        assert!(TemplateName::parse("").is_err());
        assert!(TemplateName::parse(" \t ").is_err());
        assert!(TemplateName::parse("a\nb").is_err());
        assert!(IamOperation::email_templates_rename(Uuid::nil(), " ").is_err());
    }

    #[test]
    fn spec_iam_email_templates_update_1_a_structure_is_an_object_of_bounded_size_and_a_name_is_optional()
     {
        let id = Uuid::nil();
        let structure = serde_json::json!({ "children": [] });
        let kept = IamOperation::email_templates_update(id, None, &structure).unwrap();
        let renamed = IamOperation::email_templates_update(id, Some(" New "), &structure).unwrap();
        assert!(matches!(
            kept,
            IamOperation::EmailTemplatesUpdate { name: None, .. }
        ));
        match renamed {
            IamOperation::EmailTemplatesUpdate {
                name: Some(name),
                structure: parsed,
                ..
            } => {
                assert_eq!(name.as_str(), "New");
                assert_eq!(parsed.as_value(), &structure);
            }
            other => panic!("unexpected {other:?}"),
        }
        for bad in [
            serde_json::json!([]),
            serde_json::json!("text"),
            serde_json::json!(null),
        ] {
            assert!(IamOperation::email_templates_update(id, None, &bad).is_err());
        }
        assert!(IamOperation::email_templates_update(id, Some(" "), &structure).is_err());
        let wrapper = serde_json::to_vec(&serde_json::json!({ "k": "" }))
            .unwrap()
            .len();
        let fits = serde_json::json!({ "k": "a".repeat(MAX_TEMPLATE_BODY_BYTES - wrapper) });
        let too_big = serde_json::json!({ "k": "a".repeat(MAX_TEMPLATE_BODY_BYTES - wrapper + 1) });
        assert!(IamOperation::email_templates_update(id, None, &fits).is_ok());
        assert!(IamOperation::email_templates_update(id, None, &too_big).is_err());
    }

    #[test]
    fn spec_iam_email_templates_1_the_email_type_and_the_format_are_closed_sets() {
        for (text, kind) in [
            ("reset_password", EmailType::ResetPassword),
            ("magic_link", EmailType::MagicLink),
            ("email_verification", EmailType::EmailVerification),
        ] {
            assert_eq!(EmailType::parse(text).unwrap(), kind);
            assert_eq!(kind.as_str(), text);
        }
        for (text, format) in [("json", ExportFormat::Json), ("mjml", ExportFormat::Mjml)] {
            assert_eq!(ExportFormat::parse(text).unwrap(), format);
            assert_eq!(format.as_str(), text);
        }
        assert!(EmailType::parse("Magic_Link").is_err());
        assert!(EmailType::parse("").is_err());
        assert!(ExportFormat::parse("html").is_err());
        assert!(IamOperation::email_templates_variables("x").is_err());
        assert!(IamOperation::email_templates_export(Uuid::nil(), "pdf").is_err());
    }

    #[test]
    fn spec_iam_email_templates_1_a_body_is_exactly_one_of_mjml_or_a_structure() {
        let structure = serde_json::json!({ "children": [] });

        assert_eq!(
            TemplateBody::parse(Some("<mjml/>"), None).unwrap(),
            TemplateBody::Mjml("<mjml/>".to_string())
        );
        assert_eq!(
            TemplateBody::parse(None, Some(&structure)).unwrap(),
            TemplateBody::Structure(structure.clone())
        );
        assert!(TemplateBody::parse(Some("<mjml/>"), Some(&structure)).is_err());
        assert!(TemplateBody::parse(None, None).is_err());
        assert!(TemplateBody::parse(Some("  "), None).is_err());
        assert!(TemplateBody::parse(None, Some(&serde_json::json!([]))).is_err());
        assert!(TemplateBody::parse(None, Some(&serde_json::json!("text"))).is_err());
    }

    #[test]
    fn spec_iam_email_templates_1_a_body_is_at_most_256_kib() {
        let exact = "a".repeat(MAX_TEMPLATE_BODY_BYTES);
        let over = "a".repeat(MAX_TEMPLATE_BODY_BYTES + 1);
        let wrapper = serde_json::to_vec(&serde_json::json!({ "k": "" }))
            .unwrap()
            .len();
        let fits = serde_json::json!({ "k": "a".repeat(MAX_TEMPLATE_BODY_BYTES - wrapper) });
        let too_big = serde_json::json!({ "k": "a".repeat(MAX_TEMPLATE_BODY_BYTES - wrapper + 1) });

        assert!(TemplateBody::parse(Some(&exact), None).is_ok());
        assert!(TemplateBody::parse(Some(&over), None).is_err());
        assert!(TemplateBody::parse(None, Some(&fits)).is_ok());
        assert!(TemplateBody::parse(None, Some(&too_big)).is_err());
    }

    #[test]
    fn spec_iam_email_templates_1_a_create_refuses_a_bad_name_type_or_body() {
        let structure = serde_json::json!({});

        assert!(IamOperation::email_templates_create(" ", "magic_link", Some("m"), None).is_err());
        assert!(IamOperation::email_templates_create("N", "other", Some("m"), None).is_err());
        assert!(IamOperation::email_templates_create("N", "magic_link", None, None).is_err());
        assert!(
            IamOperation::email_templates_create("N", "magic_link", Some("m"), Some(&structure))
                .is_err()
        );
        assert!(
            IamOperation::email_templates_create("N", "magic_link", None, Some(&structure)).is_ok()
        );
    }

    fn organisation_update(input: OrganisationUpdateInput<'_>) -> Result<IamOperation, IamError> {
        IamOperation::organisations_update(Uuid::nil(), input)
    }

    #[test]
    fn spec_iam_organisations_3_list_and_get_read_and_create_update_and_delete_write() {
        let id = Uuid::nil();
        let operations = [
            IamOperation::organisations_list(None, None, None).unwrap(),
            IamOperation::OrganisationsGet { id },
            IamOperation::organisations_create("Acme", "acme", None, None, None, None).unwrap(),
            organisation_update(OrganisationUpdateInput {
                enabled: Some(false),
                ..Default::default()
            })
            .unwrap(),
            IamOperation::OrganisationsDelete { id },
        ];
        let expected = [
            ("organisations.list", IamAccess::Read),
            ("organisations.get", IamAccess::Read),
            ("organisations.create", IamAccess::Write),
            ("organisations.update", IamAccess::Write),
            ("organisations.delete", IamAccess::Write),
        ];

        for (operation, (name, access)) in operations.iter().zip(expected) {
            assert_eq!(operation.kind().as_str(), name);
            assert_eq!(operation.access(), access);
            assert_eq!(operation.kind().access(), access);
            assert_eq!(IamOperationKind::parse(name), Some(operation.kind()));
            assert!(IamOperationKind::ALL.contains(&operation.kind()));
            assert!(operation.check_realm("customers").is_ok());
        }
    }

    #[test]
    fn spec_iam_organisations_1_a_list_defaults_and_is_bounded_like_the_others() {
        assert_eq!(
            IamOperation::organisations_list(None, None, None).unwrap(),
            IamOperation::OrganisationsList {
                page: Page::first(),
                limit: PageSize::parse(25).unwrap(),
                search: None,
            }
        );
        assert!(IamOperation::organisations_list(Some(0), None, None).is_err());
        assert!(IamOperation::organisations_list(None, Some(51), None).is_err());
        assert!(IamOperation::organisations_list(None, None, Some("a\nb")).is_err());
    }

    #[test]
    fn spec_iam_organisations_1_a_name_is_trimmed_bounded_and_holds_no_control_character() {
        assert_eq!(OrganisationName::parse("  Acme ").unwrap().as_str(), "Acme");
        assert!(OrganisationName::parse(&"é".repeat(MAX_ORGANISATION_NAME_CHARS)).is_ok());
        assert!(OrganisationName::parse(&"a".repeat(MAX_ORGANISATION_NAME_CHARS + 1)).is_err());
        assert!(OrganisationName::parse(" \t ").is_err());
        assert!(OrganisationName::parse("a\nb").is_err());
        assert!(IamOperation::organisations_create(" ", "acme", None, None, None, None).is_err());
    }

    #[test]
    fn spec_iam_organisations_1_an_alias_is_a_lowercase_slug() {
        assert!(OrganisationAlias::parse("a").is_ok());
        assert!(OrganisationAlias::parse("0-acme-2").is_ok());
        assert!(OrganisationAlias::parse(&"a".repeat(63)).is_ok());
        assert!(OrganisationAlias::parse(&"a".repeat(64)).is_err());
        for bad in ["", "-a", "A", "a_b", "a b", "a.b", "é", " a"] {
            assert!(OrganisationAlias::parse(bad).is_err(), "{bad}");
        }
        assert!(
            IamOperation::organisations_create("Acme", "Bad Alias", None, None, None, None)
                .is_err()
        );
    }

    #[test]
    fn spec_iam_organisations_1_a_description_is_bounded_and_holds_no_control_character() {
        assert!(OrganisationDescription::parse("").is_ok());
        assert!(
            OrganisationDescription::parse(&"é".repeat(MAX_ORGANISATION_DESCRIPTION_CHARS)).is_ok()
        );
        assert!(
            OrganisationDescription::parse(&"a".repeat(MAX_ORGANISATION_DESCRIPTION_CHARS + 1))
                .is_err()
        );
        assert!(OrganisationDescription::parse("a\tb").is_err());
    }

    #[test]
    fn spec_iam_organisations_1_a_domain_is_a_lowercased_hostname() {
        assert_eq!(
            OrganisationDomain::parse("Mail.Acme.COM").unwrap().as_str(),
            "mail.acme.com"
        );
        assert!(OrganisationDomain::parse("localhost").is_ok());
        assert!(OrganisationDomain::parse("a-b.example").is_ok());
        let long_label = format!("{}.com", "a".repeat(63));
        assert!(OrganisationDomain::parse(&long_label).is_ok());
        assert!(OrganisationDomain::parse(&format!("{}.com", "a".repeat(64))).is_err());
        let max = format!("{0}.{0}.{0}.{1}", "a".repeat(63), "a".repeat(61));
        assert_eq!(max.len(), 253);
        assert!(OrganisationDomain::parse(&max).is_ok());
        assert!(OrganisationDomain::parse(&format!("{max}a")).is_err());
        for bad in [
            "",
            ".",
            "a..b",
            ".a.com",
            "a.com.",
            "-a.com",
            "a-.com",
            "a_b.com",
            "a b.com",
            "https://a.com",
            "a.com/x",
            "a.com:80",
            "é.com",
        ] {
            assert!(OrganisationDomain::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn spec_iam_organisations_1_a_redirect_url_is_https_or_loopback_http_without_fragment() {
        for ok in [
            "https://acme.com/cb",
            "http://localhost:3000/cb",
            "http://127.0.0.1/cb",
            "http://[::1]:8080/",
        ] {
            assert_eq!(RedirectUrl::parse(ok).unwrap().as_str(), ok);
        }
        let long = format!("https://a.com/{}", "a".repeat(MAX_REDIRECT_URI_CHARS));
        for bad in [
            "",
            "http://acme.com/cb",
            "https://acme.com/cb#frag",
            "myapp://cb",
            "javascript:alert(1)",
            "acme.com/cb",
            "https://",
            "https://a b.com",
            long.as_str(),
        ] {
            assert!(RedirectUrl::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn spec_iam_organisations_1_a_create_defaults_enabled_and_refuses_bad_fields() {
        let IamOperation::OrganisationsCreate {
            enabled,
            domain,
            description,
            redirect_url,
            ..
        } = IamOperation::organisations_create("Acme", "acme", None, None, None, None).unwrap()
        else {
            panic!("a create");
        };
        assert!(enabled);
        assert_eq!((domain, description, redirect_url), (None, None, None));

        assert!(matches!(
            IamOperation::organisations_create("Acme", "acme", None, None, Some(false), None)
                .unwrap(),
            IamOperation::OrganisationsCreate { enabled: false, .. }
        ));
        assert!(
            IamOperation::organisations_create("A", "a", None, Some("bad domain"), None, None)
                .is_err()
        );
        assert!(
            IamOperation::organisations_create("A", "a", None, None, None, Some("http://x.com"))
                .is_err()
        );
        assert!(
            IamOperation::organisations_create(
                "A",
                "a",
                Some(&"a".repeat(MAX_ORGANISATION_DESCRIPTION_CHARS + 1)),
                None,
                None,
                None
            )
            .is_err()
        );
    }

    #[test]
    fn spec_iam_organisations_1_an_update_needs_a_field_and_a_null_clears() {
        assert!(organisation_update(OrganisationUpdateInput::default()).is_err());
        assert!(
            organisation_update(OrganisationUpdateInput {
                name: Some(" "),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            organisation_update(OrganisationUpdateInput {
                alias: Some("Bad"),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            organisation_update(OrganisationUpdateInput {
                domain: Some(Some("a b")),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            organisation_update(OrganisationUpdateInput {
                redirect_url: Some(Some("http://x.com")),
                ..Default::default()
            })
            .is_err()
        );

        let IamOperation::OrganisationsUpdate {
            name,
            alias,
            description,
            domain,
            enabled,
            redirect_url,
            ..
        } = organisation_update(OrganisationUpdateInput {
            description: Some(None),
            domain: Some(None),
            redirect_url: Some(None),
            ..Default::default()
        })
        .unwrap()
        else {
            panic!("an update");
        };
        assert_eq!((name, alias, enabled), (None, None, None));
        assert_eq!(description, Some(Setting::Clear));
        assert_eq!(domain, Some(Setting::Clear));
        assert_eq!(redirect_url, Some(Setting::Clear));

        let IamOperation::OrganisationsUpdate { domain, .. } =
            organisation_update(OrganisationUpdateInput {
                domain: Some(Some("ACME.com")),
                ..Default::default()
            })
            .unwrap()
        else {
            panic!("an update");
        };
        assert_eq!(
            domain,
            Some(Setting::Set(OrganisationDomain::parse("acme.com").unwrap()))
        );
    }
}
