use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use super::IamError;
use super::operation::{
    ApplicationName, BackchannelLogoutUri, IamOperation, OrganisationAlias,
    OrganisationDescription, OrganisationDomain, OrganisationName, Permission, PortalThemeName,
    PortalThemeTokens, RedirectEntry, RedirectUri, RedirectUrl, RoleDescription, RoleName, Setting,
    TemplateBody, TemplateName, TokenLifetime, WebOrigin,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type")]
enum OperationPayload<'a> {
    #[serde(rename = "applications.list")]
    ApplicationsList {
        page: u32,
        limit: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        search: Option<&'a str>,
    },
    #[serde(rename = "applications.get")]
    ApplicationsGet { id: Uuid },
    #[serde(rename = "admin_access.issue")]
    AdminAccessIssue,
    #[serde(rename = "admin_user.issue")]
    AdminUserIssue { email: &'a str },
    #[serde(rename = "realms.create")]
    RealmsCreate {
        name: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        display_name: Option<&'a str>,
    },
    #[serde(rename = "users.list")]
    UsersList {
        page: u32,
        limit: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        search: Option<&'a str>,
    },
    #[serde(rename = "users.get")]
    UsersGet { id: Uuid },
    #[serde(rename = "users.create")]
    UsersCreate {
        email: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        firstname: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        lastname: Option<&'a str>,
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
        name: &'a str,
        kind: &'static str,
        client_id: &'a str,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        redirect_uris: Vec<&'a str>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        web_origins: Vec<&'a str>,
    },
    #[serde(rename = "applications.update")]
    ApplicationsUpdate {
        id: Uuid,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        consent_required: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        require_pkce: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        direct_access_grants_enabled: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        oauth_device_code_grant_enabled: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        access_token_lifetime: Option<Option<u32>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        refresh_token_lifetime: Option<Option<u32>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        id_token_lifetime: Option<Option<u32>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        temporary_token_lifetime: Option<Option<u32>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        backchannel_logout_uri: Option<Option<&'a str>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        backchannel_logout_session_required: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        redirect_uris: Option<Vec<EntryPayload<'a>>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        post_logout_redirect_uris: Option<Vec<EntryPayload<'a>>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        web_origins: Option<Vec<&'a str>>,
    },
    #[serde(rename = "applications.delete")]
    ApplicationsDelete { id: Uuid },
    #[serde(rename = "applications.reveal_secret")]
    ApplicationsRevealSecret { id: Uuid },
    #[serde(rename = "roles.list")]
    RolesList {
        page: u32,
        limit: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        search: Option<&'a str>,
    },
    #[serde(rename = "roles.get")]
    RolesGet { id: Uuid },
    #[serde(rename = "roles.create")]
    RolesCreate {
        name: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        description: Option<&'a str>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        permissions: Vec<&'a str>,
    },
    #[serde(rename = "roles.update")]
    RolesUpdate {
        id: Uuid,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        description: Option<Option<&'a str>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        require_mfa: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        permissions: Option<Vec<&'a str>>,
    },
    #[serde(rename = "roles.delete")]
    RolesDelete { id: Uuid },
    #[serde(rename = "organisations.list")]
    OrganisationsList {
        page: u32,
        limit: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        search: Option<&'a str>,
    },
    #[serde(rename = "organisations.get")]
    OrganisationsGet { id: Uuid },
    #[serde(rename = "organisations.create")]
    OrganisationsCreate {
        name: &'a str,
        alias: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        description: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        domain: Option<&'a str>,
        enabled: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        redirect_url: Option<&'a str>,
    },
    #[serde(rename = "organisations.update")]
    OrganisationsUpdate {
        id: Uuid,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        alias: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        description: Option<Option<&'a str>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        domain: Option<Option<&'a str>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        enabled: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        redirect_url: Option<Option<&'a str>>,
    },
    #[serde(rename = "organisations.delete")]
    OrganisationsDelete { id: Uuid },
    #[serde(rename = "email_templates.list")]
    EmailTemplatesList {
        page: u32,
        limit: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        search: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        email_type: Option<&'static str>,
    },
    #[serde(rename = "email_templates.get")]
    EmailTemplatesGet { id: Uuid },
    #[serde(rename = "email_templates.variables")]
    EmailTemplatesVariables { email_type: &'static str },
    #[serde(rename = "email_templates.export")]
    EmailTemplatesExport { id: Uuid, format: &'static str },
    #[serde(rename = "email_templates.create")]
    EmailTemplatesCreate {
        name: &'a str,
        email_type: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        mjml: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        structure: Option<&'a Value>,
    },
    #[serde(rename = "email_templates.rename")]
    EmailTemplatesRename { id: Uuid, name: &'a str },
    #[serde(rename = "email_templates.update")]
    EmailTemplatesUpdate {
        id: Uuid,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<&'a str>,
        structure: &'a Value,
    },
    #[serde(rename = "email_templates.delete")]
    EmailTemplatesDelete { id: Uuid },
    #[serde(rename = "portal_pages.get")]
    PortalPagesGet {
        theme_id: Uuid,
        page_type: &'static str,
    },
    #[serde(rename = "portal_pages.put")]
    PortalPagesPut {
        theme_id: Uuid,
        page_type: &'static str,
        tree: &'a Value,
    },
    #[serde(rename = "portal_themes.list")]
    PortalThemesList,
    #[serde(rename = "portal_themes.get")]
    PortalThemesGet { theme_id: Uuid },
    #[serde(rename = "portal_themes.create")]
    PortalThemesCreate {
        name: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        tokens: Option<&'a Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        copy_of: Option<Uuid>,
    },
    #[serde(rename = "portal_themes.update")]
    PortalThemesUpdate {
        theme_id: Uuid,
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tokens: Option<&'a Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        remove_dark_palette: Option<bool>,
    },
    #[serde(rename = "portal_themes.delete")]
    PortalThemesDelete { theme_id: Uuid },
    #[serde(rename = "portal_themes.activate")]
    PortalThemesActivate {
        theme_id: Uuid,
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        fill: BTreeMap<&'static str, &'a Value>,
    },
    #[serde(rename = "portal_themes.deactivate")]
    PortalThemesDeactivate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct EntryPayload<'a> {
    value: &'a str,
    enabled: bool,
}

fn entries(entries: &[RedirectEntry]) -> Vec<EntryPayload<'_>> {
    entries
        .iter()
        .map(|entry| EntryPayload {
            value: entry.value.as_str(),
            enabled: entry.enabled,
        })
        .collect()
}

fn lifetime(setting: &Option<Setting<TokenLifetime>>) -> Option<Option<u32>> {
    setting.as_ref().map(|setting| match setting {
        Setting::Set(lifetime) => Some(lifetime.seconds()),
        Setting::Clear => None,
    })
}

fn description(setting: &Option<Setting<RoleDescription>>) -> Option<Option<&str>> {
    setting.as_ref().map(|setting| match setting {
        Setting::Set(text) => Some(text.as_str()),
        Setting::Clear => None,
    })
}

fn cleared<T>(setting: &Option<Setting<T>>, text: impl Fn(&T) -> &str) -> Option<Option<&str>> {
    setting.as_ref().map(|setting| match setting {
        Setting::Set(value) => Some(text(value)),
        Setting::Clear => None,
    })
}

fn backchannel(setting: &Option<Setting<BackchannelLogoutUri>>) -> Option<Option<&str>> {
    setting.as_ref().map(|setting| match setting {
        Setting::Set(uri) => Some(uri.as_str()),
        Setting::Clear => None,
    })
}

#[derive(Debug, Clone, Copy)]
pub struct AskedOperation<'a> {
    pub operation: &'a IamOperation,
    pub requester: Option<&'a str>,
}

impl<'a> OperationPayload<'a> {
    fn new(asked: AskedOperation<'a>) -> Result<Self, IamError> {
        let AskedOperation {
            operation,
            requester,
        } = asked;

        Ok(match operation {
            IamOperation::ApplicationsList {
                page,
                limit,
                search,
            } => Self::ApplicationsList {
                page: page.value(),
                limit: limit.value(),
                search: search.as_ref().map(|term| term.as_str()),
            },
            IamOperation::ApplicationsGet { id } => Self::ApplicationsGet { id: *id },
            IamOperation::AdminAccessIssue => Self::AdminAccessIssue,
            IamOperation::AdminUserIssue => Self::AdminUserIssue {
                email: requester
                    .ok_or_else(|| IamError::invalid("an admin user is issued to a person"))?,
            },
            IamOperation::RealmsCreate { name, display_name } => Self::RealmsCreate {
                name: name.as_str(),
                display_name: display_name.as_ref().map(|display| display.as_str()),
            },
            IamOperation::UsersList {
                page,
                limit,
                search,
            } => Self::UsersList {
                page: page.value(),
                limit: limit.value(),
                search: search.as_ref().map(|term| term.as_str()),
            },
            IamOperation::UsersGet { id } => Self::UsersGet { id: *id },
            IamOperation::UsersCreate {
                email,
                firstname,
                lastname,
            } => Self::UsersCreate {
                email: email.as_str(),
                firstname: firstname.as_ref().map(|name| name.as_str()),
                lastname: lastname.as_ref().map(|name| name.as_str()),
            },
            IamOperation::UsersSetEnabled { id, enabled } => Self::UsersSetEnabled {
                id: *id,
                enabled: *enabled,
            },
            IamOperation::UsersResetPassword { id } => Self::UsersResetPassword { id: *id },
            IamOperation::UsersUnlock { id } => Self::UsersUnlock { id: *id },
            IamOperation::UsersRevokeSessions { id } => Self::UsersRevokeSessions { id: *id },
            IamOperation::UsersDelete { id } => Self::UsersDelete { id: *id },
            IamOperation::ApplicationsCreate {
                name,
                kind,
                client_id,
                redirect_uris,
                web_origins,
            } => Self::ApplicationsCreate {
                name: name.as_str(),
                kind: kind.as_str(),
                client_id: client_id.as_str(),
                redirect_uris: redirect_uris.iter().map(RedirectUri::as_str).collect(),
                web_origins: web_origins.iter().map(WebOrigin::as_str).collect(),
            },
            IamOperation::ApplicationsUpdate {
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
            } => Self::ApplicationsUpdate {
                id: *id,
                name: name.as_ref().map(ApplicationName::as_str),
                enabled: *enabled,
                consent_required: *consent_required,
                require_pkce: *require_pkce,
                direct_access_grants_enabled: *direct_access_grants_enabled,
                oauth_device_code_grant_enabled: *oauth_device_code_grant_enabled,
                access_token_lifetime: lifetime(access_token_lifetime),
                refresh_token_lifetime: lifetime(refresh_token_lifetime),
                id_token_lifetime: lifetime(id_token_lifetime),
                temporary_token_lifetime: lifetime(temporary_token_lifetime),
                backchannel_logout_uri: backchannel(backchannel_logout_uri),
                backchannel_logout_session_required: *backchannel_logout_session_required,
                redirect_uris: redirect_uris.as_deref().map(entries),
                post_logout_redirect_uris: post_logout_redirect_uris.as_deref().map(entries),
                web_origins: web_origins
                    .as_ref()
                    .map(|origins| origins.iter().map(WebOrigin::as_str).collect()),
            },
            IamOperation::ApplicationsDelete { id } => Self::ApplicationsDelete { id: *id },
            IamOperation::ApplicationsRevealSecret { id } => {
                Self::ApplicationsRevealSecret { id: *id }
            }
            IamOperation::RolesList {
                page,
                limit,
                search,
            } => Self::RolesList {
                page: page.value(),
                limit: limit.value(),
                search: search.as_ref().map(|term| term.as_str()),
            },
            IamOperation::RolesGet { id } => Self::RolesGet { id: *id },
            IamOperation::RolesCreate {
                name,
                description,
                permissions,
            } => Self::RolesCreate {
                name: name.as_str(),
                description: description.as_ref().map(RoleDescription::as_str),
                permissions: permissions.iter().map(Permission::as_str).collect(),
            },
            IamOperation::RolesUpdate {
                id,
                name,
                description: new_description,
                require_mfa,
                permissions,
            } => Self::RolesUpdate {
                id: *id,
                name: name.as_ref().map(RoleName::as_str),
                description: description(new_description),
                require_mfa: *require_mfa,
                permissions: permissions
                    .as_ref()
                    .map(|set| set.iter().map(Permission::as_str).collect()),
            },
            IamOperation::RolesDelete { id } => Self::RolesDelete { id: *id },
            IamOperation::OrganisationsList {
                page,
                limit,
                search,
            } => Self::OrganisationsList {
                page: page.value(),
                limit: limit.value(),
                search: search.as_ref().map(|term| term.as_str()),
            },
            IamOperation::OrganisationsGet { id } => Self::OrganisationsGet { id: *id },
            IamOperation::OrganisationsCreate {
                name,
                alias,
                description,
                domain,
                enabled,
                redirect_url,
            } => Self::OrganisationsCreate {
                name: name.as_str(),
                alias: alias.as_str(),
                description: description.as_ref().map(OrganisationDescription::as_str),
                domain: domain.as_ref().map(OrganisationDomain::as_str),
                enabled: *enabled,
                redirect_url: redirect_url.as_ref().map(RedirectUrl::as_str),
            },
            IamOperation::OrganisationsUpdate {
                id,
                name,
                alias,
                description,
                domain,
                enabled,
                redirect_url,
            } => Self::OrganisationsUpdate {
                id: *id,
                name: name.as_ref().map(OrganisationName::as_str),
                alias: alias.as_ref().map(OrganisationAlias::as_str),
                description: cleared(description, OrganisationDescription::as_str),
                domain: cleared(domain, OrganisationDomain::as_str),
                enabled: *enabled,
                redirect_url: cleared(redirect_url, RedirectUrl::as_str),
            },
            IamOperation::OrganisationsDelete { id } => Self::OrganisationsDelete { id: *id },
            IamOperation::EmailTemplatesList {
                page,
                limit,
                search,
                email_type,
            } => Self::EmailTemplatesList {
                page: page.value(),
                limit: limit.value(),
                search: search.as_ref().map(|term| term.as_str()),
                email_type: email_type.map(|kind| kind.as_str()),
            },
            IamOperation::EmailTemplatesGet { id } => Self::EmailTemplatesGet { id: *id },
            IamOperation::EmailTemplatesVariables { email_type } => Self::EmailTemplatesVariables {
                email_type: email_type.as_str(),
            },
            IamOperation::EmailTemplatesExport { id, format } => Self::EmailTemplatesExport {
                id: *id,
                format: format.as_str(),
            },
            IamOperation::EmailTemplatesCreate {
                name,
                email_type,
                body,
            } => Self::EmailTemplatesCreate {
                name: name.as_str(),
                email_type: email_type.as_str(),
                mjml: match body {
                    TemplateBody::Mjml(mjml) => Some(mjml.as_str()),
                    TemplateBody::Structure(_) => None,
                },
                structure: match body {
                    TemplateBody::Mjml(_) => None,
                    TemplateBody::Structure(structure) => Some(structure),
                },
            },
            IamOperation::EmailTemplatesRename { id, name } => Self::EmailTemplatesRename {
                id: *id,
                name: name.as_str(),
            },
            IamOperation::EmailTemplatesUpdate {
                id,
                name,
                structure,
            } => Self::EmailTemplatesUpdate {
                id: *id,
                name: name.as_ref().map(TemplateName::as_str),
                structure: structure.as_value(),
            },
            IamOperation::EmailTemplatesDelete { id } => Self::EmailTemplatesDelete { id: *id },
            IamOperation::PortalPagesGet {
                theme_id,
                page_type,
            } => Self::PortalPagesGet {
                theme_id: *theme_id,
                page_type: page_type.as_str(),
            },
            IamOperation::PortalPagesPut {
                theme_id,
                page_type,
                tree,
            } => Self::PortalPagesPut {
                theme_id: *theme_id,
                page_type: page_type.as_str(),
                tree: tree.as_value(),
            },
            IamOperation::PortalThemesList => Self::PortalThemesList,
            IamOperation::PortalThemesGet { theme_id } => Self::PortalThemesGet {
                theme_id: *theme_id,
            },
            IamOperation::PortalThemesCreate {
                name,
                tokens,
                copy_of,
            } => Self::PortalThemesCreate {
                name: name.as_str(),
                tokens: tokens.as_ref().map(PortalThemeTokens::as_value),
                copy_of: *copy_of,
            },
            IamOperation::PortalThemesUpdate {
                theme_id,
                name,
                tokens,
                remove_dark_palette,
            } => Self::PortalThemesUpdate {
                theme_id: *theme_id,
                name: name.as_ref().map(PortalThemeName::as_str),
                tokens: tokens.as_ref().map(PortalThemeTokens::as_value),
                remove_dark_palette: *remove_dark_palette,
            },
            IamOperation::PortalThemesDelete { theme_id } => Self::PortalThemesDelete {
                theme_id: *theme_id,
            },
            IamOperation::PortalThemesActivate { theme_id, fill } => Self::PortalThemesActivate {
                theme_id: *theme_id,
                fill: fill
                    .iter()
                    .map(|(page_type, tree)| (page_type.as_str(), tree.as_value()))
                    .collect(),
            },
            IamOperation::PortalThemesDeactivate => Self::PortalThemesDeactivate,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IamActionPayload<'a> {
    deployment_id: Uuid,
    namespace: &'a str,
    request_id: Uuid,
    realm: &'a str,
    operation: OperationPayload<'a>,
    sealing_key: Value,
    expires_at: DateTime<Utc>,
}

impl<'a> IamActionPayload<'a> {
    pub fn new(
        deployment_id: Uuid,
        namespace: &'a str,
        request_id: Uuid,
        realm: &'a str,
        operation: AskedOperation<'a>,
        sealing_key: Value,
        expires_at: DateTime<Utc>,
    ) -> Result<Self, IamError> {
        Ok(Self {
            deployment_id,
            namespace,
            request_id,
            realm,
            operation: OperationPayload::new(operation)?,
            sealing_key,
            expires_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use serde_json::json;

    use super::*;
    use crate::iam::operation::{ApplicationUpdateInput, RedirectEntryInput};

    fn at() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, 24, 10, 5, 0).unwrap()
    }

    fn payload_for(operation: &IamOperation, requester: Option<&str>) -> Value {
        serde_json::to_value(
            IamActionPayload::new(
                Uuid::nil(),
                "production-auth",
                Uuid::from_u128(9),
                "master",
                AskedOperation {
                    operation,
                    requester,
                },
                json!({ "kty": "RSA", "n": "AQ", "e": "AQAB", "alg": "RSA-OAEP-256" }),
                at(),
            )
            .unwrap(),
        )
        .unwrap()
    }

    fn payload(operation: &IamOperation) -> Value {
        payload_for(operation, None)
    }

    #[test]
    fn issuing_an_admin_user_carries_the_requester_email() {
        assert_eq!(
            payload_for(&IamOperation::AdminUserIssue, Some("alice@acme.test"))["operation"],
            json!({ "type": "admin_user.issue", "email": "alice@acme.test" })
        );
    }

    #[test]
    fn an_admin_user_without_a_requester_is_not_recorded() {
        assert!(
            IamActionPayload::new(
                Uuid::nil(),
                "production-auth",
                Uuid::from_u128(9),
                "master",
                AskedOperation {
                    operation: &IamOperation::AdminUserIssue,
                    requester: None,
                },
                json!({}),
                at(),
            )
            .is_err()
        );
    }

    #[test]
    fn the_requester_email_is_carried_by_no_other_operation() {
        assert_eq!(
            payload_for(&IamOperation::AdminAccessIssue, Some("alice@acme.test"))["operation"],
            json!({ "type": "admin_access.issue" })
        );
    }

    #[test]
    fn a_list_carries_every_field_of_the_contract_with_page_and_limit_always_present() {
        let operation = IamOperation::applications_list(None, None, None).unwrap();

        assert_eq!(
            payload(&operation),
            json!({
                "deployment_id": Uuid::nil(),
                "namespace": "production-auth",
                "request_id": Uuid::from_u128(9),
                "realm": "master",
                "operation": { "type": "applications.list", "page": 1, "limit": 25 },
                "sealing_key": { "kty": "RSA", "n": "AQ", "e": "AQAB", "alg": "RSA-OAEP-256" },
                "expires_at": "2026-10-24T10:05:00Z"
            })
        );
    }

    #[test]
    fn a_search_term_is_carried_only_when_there_is_one() {
        let operation = IamOperation::applications_list(Some(2), Some(10), Some("web")).unwrap();

        assert_eq!(
            payload(&operation)["operation"],
            json!({ "type": "applications.list", "page": 2, "limit": 10, "search": "web" })
        );
    }

    #[test]
    fn a_get_carries_the_id_alone() {
        let id = Uuid::from_u128(5);

        assert_eq!(
            payload(&IamOperation::ApplicationsGet { id })["operation"],
            json!({ "type": "applications.get", "id": id })
        );
    }

    #[test]
    fn spec_realms_create_r1_creating_a_realm_carries_the_display_name_only_when_there_is_one() {
        assert_eq!(
            payload(&IamOperation::realms_create("partners", Some("Acme")).unwrap())["operation"],
            json!({ "type": "realms.create", "name": "partners", "display_name": "Acme" })
        );
        assert_eq!(
            payload(&IamOperation::realms_create("partners", Some(" ")).unwrap())["operation"],
            json!({ "type": "realms.create", "name": "partners" })
        );
    }

    #[test]
    fn issuing_admin_access_carries_its_type_alone() {
        assert_eq!(
            payload(&IamOperation::AdminAccessIssue)["operation"],
            json!({ "type": "admin_access.issue" })
        );
    }

    #[test]
    fn spec_iam_users_each_operation_serializes_as_its_contract_body() {
        let id = Uuid::from_u128(5);
        let cases = [
            (
                IamOperation::users_list(None, None, None).unwrap(),
                json!({ "type": "users.list", "page": 1, "limit": 25 }),
            ),
            (
                IamOperation::users_list(Some(2), Some(10), Some("al")).unwrap(),
                json!({ "type": "users.list", "page": 2, "limit": 10, "search": "al" }),
            ),
            (
                IamOperation::UsersGet { id },
                json!({ "type": "users.get", "id": id }),
            ),
            (
                IamOperation::users_create("a@b.test", Some("Al"), None).unwrap(),
                json!({ "type": "users.create", "email": "a@b.test", "firstname": "Al" }),
            ),
            (
                IamOperation::users_create("a@b.test", None, None).unwrap(),
                json!({ "type": "users.create", "email": "a@b.test" }),
            ),
            (
                IamOperation::UsersSetEnabled { id, enabled: false },
                json!({ "type": "users.set_enabled", "id": id, "enabled": false }),
            ),
            (
                IamOperation::UsersResetPassword { id },
                json!({ "type": "users.reset_password", "id": id }),
            ),
            (
                IamOperation::UsersUnlock { id },
                json!({ "type": "users.unlock", "id": id }),
            ),
            (
                IamOperation::UsersRevokeSessions { id },
                json!({ "type": "users.revoke_sessions", "id": id }),
            ),
            (
                IamOperation::UsersDelete { id },
                json!({ "type": "users.delete", "id": id }),
            ),
        ];

        for (operation, expected) in cases {
            assert_eq!(
                payload_for(&operation, Some("alice@acme.test"))["operation"],
                expected
            );
        }
    }

    #[test]
    fn spec_iam_applications_2_each_operation_serializes_as_its_contract_body() {
        use crate::iam::operation::ApplicationKind;

        let id = Uuid::from_u128(5);
        let cases = [
            (
                IamOperation::applications_create(
                    " My App ",
                    ApplicationKind::Spa,
                    "my-app-a1b2c3",
                    Some(&["https://a.test/cb"]),
                    Some(&["https://a.test"]),
                )
                .unwrap(),
                json!({
                    "type": "applications.create",
                    "name": "My App",
                    "kind": "spa",
                    "client_id": "my-app-a1b2c3",
                    "redirect_uris": ["https://a.test/cb"],
                    "web_origins": ["https://a.test"]
                }),
            ),
            (
                IamOperation::applications_create("Job", ApplicationKind::M2m, "job", None, None)
                    .unwrap(),
                json!({
                    "type": "applications.create",
                    "name": "Job",
                    "kind": "m2m",
                    "client_id": "job"
                }),
            ),
            (
                IamOperation::applications_update(
                    id,
                    ApplicationUpdateInput {
                        name: Some("New"),
                        enabled: Some(false),
                        ..Default::default()
                    },
                )
                .unwrap(),
                json!({
                    "type": "applications.update", "id": id, "name": "New", "enabled": false
                }),
            ),
            (
                IamOperation::applications_update(
                    id,
                    ApplicationUpdateInput {
                        redirect_uris: Some(&[]),
                        web_origins: Some(&[]),
                        ..Default::default()
                    },
                )
                .unwrap(),
                json!({
                    "type": "applications.update", "id": id,
                    "redirect_uris": [], "web_origins": []
                }),
            ),
            (
                IamOperation::applications_update(
                    id,
                    ApplicationUpdateInput {
                        enabled: Some(true),
                        consent_required: Some(true),
                        require_pkce: Some(false),
                        direct_access_grants_enabled: Some(true),
                        oauth_device_code_grant_enabled: Some(false),
                        access_token_lifetime: Some(Some(300)),
                        refresh_token_lifetime: Some(None),
                        id_token_lifetime: Some(Some(60)),
                        temporary_token_lifetime: Some(None),
                        backchannel_logout_uri: Some(Some("https://a.test/logout")),
                        backchannel_logout_session_required: Some(true),
                        redirect_uris: Some(&[
                            RedirectEntryInput {
                                value: "https://a.test/cb",
                                enabled: false,
                            },
                            RedirectEntryInput {
                                value: "https://a.test/cb2",
                                enabled: true,
                            },
                        ]),
                        post_logout_redirect_uris: Some(&[RedirectEntryInput {
                            value: "https://a.test/bye",
                            enabled: true,
                        }]),
                        web_origins: Some(&["https://a.test"]),
                        ..Default::default()
                    },
                )
                .unwrap(),
                json!({
                    "type": "applications.update", "id": id, "enabled": true,
                    "consent_required": true, "require_pkce": false,
                    "direct_access_grants_enabled": true,
                    "oauth_device_code_grant_enabled": false,
                    "access_token_lifetime": 300, "refresh_token_lifetime": null,
                    "id_token_lifetime": 60, "temporary_token_lifetime": null,
                    "backchannel_logout_uri": "https://a.test/logout",
                    "backchannel_logout_session_required": true,
                    "redirect_uris": [
                        { "value": "https://a.test/cb", "enabled": false },
                        { "value": "https://a.test/cb2", "enabled": true }
                    ],
                    "post_logout_redirect_uris": [
                        { "value": "https://a.test/bye", "enabled": true }
                    ],
                    "web_origins": ["https://a.test"]
                }),
            ),
            (
                IamOperation::applications_update(
                    id,
                    ApplicationUpdateInput {
                        backchannel_logout_uri: Some(None),
                        ..Default::default()
                    },
                )
                .unwrap(),
                json!({
                    "type": "applications.update", "id": id, "backchannel_logout_uri": null
                }),
            ),
            (
                IamOperation::ApplicationsRevealSecret { id },
                json!({ "type": "applications.reveal_secret", "id": id }),
            ),
            (
                IamOperation::ApplicationsDelete { id },
                json!({ "type": "applications.delete", "id": id }),
            ),
        ];

        for (operation, expected) in cases {
            assert_eq!(payload(&operation)["operation"], expected);
        }
    }

    #[test]
    fn spec_iam_roles_2_each_operation_serializes_as_its_contract_body() {
        use crate::iam::operation::RoleUpdateInput;

        let id = Uuid::from_u128(5);
        let cases = [
            (
                IamOperation::roles_list(None, None, None).unwrap(),
                json!({ "type": "roles.list", "page": 1, "limit": 25 }),
            ),
            (
                IamOperation::roles_list(Some(2), Some(10), Some("aud")).unwrap(),
                json!({ "type": "roles.list", "page": 2, "limit": 10, "search": "aud" }),
            ),
            (
                IamOperation::RolesGet { id },
                json!({ "type": "roles.get", "id": id }),
            ),
            (
                IamOperation::roles_create(" Auditor ", Some("Reads"), Some(&["a:read", "b"]))
                    .unwrap(),
                json!({
                    "type": "roles.create",
                    "name": "Auditor",
                    "description": "Reads",
                    "permissions": ["a:read", "b"]
                }),
            ),
            (
                IamOperation::roles_create("Auditor", None, None).unwrap(),
                json!({ "type": "roles.create", "name": "Auditor" }),
            ),
            (
                IamOperation::roles_update(
                    id,
                    RoleUpdateInput {
                        name: Some("New"),
                        description: Some(None),
                        require_mfa: Some(true),
                        permissions: Some(&[]),
                    },
                )
                .unwrap(),
                json!({
                    "type": "roles.update", "id": id, "name": "New", "description": null,
                    "require_mfa": true, "permissions": []
                }),
            ),
            (
                IamOperation::roles_update(
                    id,
                    RoleUpdateInput {
                        description: Some(Some("Reads")),
                        ..Default::default()
                    },
                )
                .unwrap(),
                json!({ "type": "roles.update", "id": id, "description": "Reads" }),
            ),
            (
                IamOperation::RolesDelete { id },
                json!({ "type": "roles.delete", "id": id }),
            ),
        ];

        for (operation, expected) in cases {
            assert_eq!(payload(&operation)["operation"], expected);
        }
    }

    #[test]
    fn spec_iam_organisations_2_each_operation_serializes_as_its_contract_body() {
        use crate::iam::operation::OrganisationUpdateInput;

        let id = Uuid::from_u128(5);
        let cases = [
            (
                IamOperation::organisations_list(None, None, None).unwrap(),
                json!({ "type": "organisations.list", "page": 1, "limit": 25 }),
            ),
            (
                IamOperation::organisations_list(Some(2), Some(10), Some("ac")).unwrap(),
                json!({ "type": "organisations.list", "page": 2, "limit": 10, "search": "ac" }),
            ),
            (
                IamOperation::OrganisationsGet { id },
                json!({ "type": "organisations.get", "id": id }),
            ),
            (
                IamOperation::organisations_create(
                    " Acme ",
                    "acme",
                    Some("Customer"),
                    Some("Acme.COM"),
                    Some(false),
                    Some("https://acme.com/cb"),
                )
                .unwrap(),
                json!({
                    "type": "organisations.create",
                    "name": "Acme",
                    "alias": "acme",
                    "description": "Customer",
                    "domain": "acme.com",
                    "enabled": false,
                    "redirect_url": "https://acme.com/cb"
                }),
            ),
            (
                IamOperation::organisations_create("Acme", "acme", None, None, None, None).unwrap(),
                json!({
                    "type": "organisations.create", "name": "Acme", "alias": "acme",
                    "enabled": true
                }),
            ),
            (
                IamOperation::organisations_update(
                    id,
                    OrganisationUpdateInput {
                        name: Some("New"),
                        alias: Some("new"),
                        description: Some(None),
                        domain: Some(None),
                        enabled: Some(true),
                        redirect_url: Some(None),
                    },
                )
                .unwrap(),
                json!({
                    "type": "organisations.update", "id": id, "name": "New", "alias": "new",
                    "description": null, "domain": null, "enabled": true,
                    "redirect_url": null
                }),
            ),
            (
                IamOperation::organisations_update(
                    id,
                    OrganisationUpdateInput {
                        domain: Some(Some("acme.com")),
                        ..Default::default()
                    },
                )
                .unwrap(),
                json!({ "type": "organisations.update", "id": id, "domain": "acme.com" }),
            ),
            (
                IamOperation::OrganisationsDelete { id },
                json!({ "type": "organisations.delete", "id": id }),
            ),
        ];

        for (operation, expected) in cases {
            assert_eq!(payload(&operation)["operation"], expected);
        }
    }

    #[test]
    fn spec_iam_email_templates_2_each_operation_serializes_as_its_contract_body() {
        let id = Uuid::from_u128(6);
        let structure = json!({ "children": [{ "type": "mj-section" }] });
        let cases = [
            (
                IamOperation::email_templates_list(None, None, None, None).unwrap(),
                json!({ "type": "email_templates.list", "page": 1, "limit": 25 }),
            ),
            (
                IamOperation::email_templates_list(
                    Some(2),
                    Some(10),
                    Some("wel"),
                    Some("magic_link"),
                )
                .unwrap(),
                json!({
                    "type": "email_templates.list", "page": 2, "limit": 10,
                    "search": "wel", "email_type": "magic_link"
                }),
            ),
            (
                IamOperation::EmailTemplatesGet { id },
                json!({ "type": "email_templates.get", "id": id }),
            ),
            (
                IamOperation::email_templates_variables("reset_password").unwrap(),
                json!({ "type": "email_templates.variables", "email_type": "reset_password" }),
            ),
            (
                IamOperation::email_templates_export(id, "mjml").unwrap(),
                json!({ "type": "email_templates.export", "id": id, "format": "mjml" }),
            ),
            (
                IamOperation::email_templates_create(
                    " Welcome ",
                    "magic_link",
                    Some("<mjml/>"),
                    None,
                )
                .unwrap(),
                json!({
                    "type": "email_templates.create", "name": "Welcome",
                    "email_type": "magic_link", "mjml": "<mjml/>"
                }),
            ),
            (
                IamOperation::email_templates_create(
                    "Welcome",
                    "email_verification",
                    None,
                    Some(&structure),
                )
                .unwrap(),
                json!({
                    "type": "email_templates.create", "name": "Welcome",
                    "email_type": "email_verification", "structure": structure
                }),
            ),
            (
                IamOperation::email_templates_rename(id, " New ").unwrap(),
                json!({ "type": "email_templates.rename", "id": id, "name": "New" }),
            ),
            (
                IamOperation::email_templates_update(id, None, &json!({ "children": [] })).unwrap(),
                json!({
                    "type": "email_templates.update", "id": id,
                    "structure": { "children": [] }
                }),
            ),
            (
                IamOperation::email_templates_update(id, Some(" New "), &json!({ "children": [] }))
                    .unwrap(),
                json!({
                    "type": "email_templates.update", "id": id, "name": "New",
                    "structure": { "children": [] }
                }),
            ),
            (
                IamOperation::EmailTemplatesDelete { id },
                json!({ "type": "email_templates.delete", "id": id }),
            ),
            (
                IamOperation::portal_pages_get(id, "forgot_password").unwrap(),
                json!({
                    "type": "portal_pages.get", "theme_id": id,
                    "page_type": "forgot_password"
                }),
            ),
            (
                IamOperation::portal_pages_put(id, "login", &json!([{ "type": "box" }])).unwrap(),
                json!({
                    "type": "portal_pages.put", "theme_id": id, "page_type": "login",
                    "tree": [{ "type": "box" }]
                }),
            ),
            (
                IamOperation::PortalThemesList,
                json!({ "type": "portal_themes.list" }),
            ),
            (
                IamOperation::PortalThemesGet { theme_id: id },
                json!({ "type": "portal_themes.get", "theme_id": id }),
            ),
            (
                IamOperation::portal_themes_create(" Noel ", None, None).unwrap(),
                json!({ "type": "portal_themes.create", "name": "Noel" }),
            ),
            (
                IamOperation::portal_themes_create(
                    "Paques",
                    Some(&json!({ "colors": { "links": "#112233" } })),
                    Some(id),
                )
                .unwrap(),
                json!({
                    "type": "portal_themes.create", "name": "Paques",
                    "tokens": { "colors": { "links": "#112233" } }, "copy_of": id
                }),
            ),
            (
                IamOperation::portal_themes_update(id, None, None, Some(true)).unwrap(),
                json!({
                    "type": "portal_themes.update", "theme_id": id,
                    "remove_dark_palette": true
                }),
            ),
            (
                IamOperation::portal_themes_update(
                    id,
                    Some("New"),
                    Some(&json!({ "borders": { "buttonRadius": 4 } })),
                    None,
                )
                .unwrap(),
                json!({
                    "type": "portal_themes.update", "theme_id": id, "name": "New",
                    "tokens": { "borders": { "buttonRadius": 4 } }
                }),
            ),
            (
                IamOperation::PortalThemesDelete { theme_id: id },
                json!({ "type": "portal_themes.delete", "theme_id": id }),
            ),
            (
                IamOperation::portal_themes_activate(id, &[]).unwrap(),
                json!({ "type": "portal_themes.activate", "theme_id": id }),
            ),
            (
                IamOperation::portal_themes_activate(
                    id,
                    &[
                        ("register", &json!([])),
                        ("login", &json!([{ "type": "box" }])),
                    ],
                )
                .unwrap(),
                json!({
                    "type": "portal_themes.activate", "theme_id": id,
                    "fill": { "login": [{ "type": "box" }], "register": [] }
                }),
            ),
            (
                IamOperation::PortalThemesDeactivate,
                json!({ "type": "portal_themes.deactivate" }),
            ),
        ];

        for (operation, expected) in cases {
            assert_eq!(payload(&operation)["operation"], expected);
        }
    }
}
