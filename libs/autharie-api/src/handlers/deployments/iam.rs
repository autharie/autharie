use std::collections::BTreeMap;

use autharie_auth::Identity;
use autharie_core::{
    agents::registry::SealingJwk,
    deployments::DeploymentId,
    iam::{
        Envelope, IamOperation,
        entities::{IamFetch, IamInput},
        operation::{
            ApplicationKind, ApplicationUpdateInput, OrganisationUpdateInput, RedirectEntryInput,
            RoleUpdateInput,
        },
        ports::IamService,
    },
    organisation::OrganisationId,
};
use axum::{
    Extension, Json,
    extract::{State, rejection::JsonRejection},
};
use axum_extra::routing::TypedPath;
use serde::{Deserialize, Deserializer, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{errors::ApiError, response::Response, state::AppState};

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path("/organisations/{organisation_id}/deployments/{deployment_id}/iam/requests")]
pub struct IamRequestsRoute {
    pub organisation_id: Uuid,
    pub deployment_id: Uuid,
}

#[derive(TypedPath, IntoParams, Deserialize)]
#[typed_path(
    "/organisations/{organisation_id}/deployments/{deployment_id}/iam/requests/{request_id}"
)]
pub struct IamRequestRoute {
    pub organisation_id: Uuid,
    pub deployment_id: Uuid,
    pub request_id: Uuid,
}

#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ApplicationKindBody {
    Spa,
    Native,
    Web,
    M2m,
}

impl From<ApplicationKindBody> for ApplicationKind {
    fn from(kind: ApplicationKindBody) -> Self {
        match kind {
            ApplicationKindBody::Spa => Self::Spa,
            ApplicationKindBody::Native => Self::Native,
            ApplicationKindBody::Web => Self::Web,
            ApplicationKindBody::M2m => Self::M2m,
        }
    }
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RedirectEntryBody {
    #[schema(max_length = 2048, example = "https://portal.acme.test/callback")]
    pub value: String,
    #[serde(default = "enabled_by_default")]
    #[schema(default = true)]
    pub enabled: bool,
}

fn enabled_by_default() -> bool {
    true
}

fn nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Deserialize, ToSchema)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum IamOperationBody {
    #[serde(rename = "applications.list")]
    ApplicationsList {
        #[schema(minimum = 1, example = 1)]
        page: Option<u32>,
        #[schema(minimum = 1, maximum = 50, example = 25)]
        limit: Option<u32>,
        search: Option<String>,
    },
    #[serde(rename = "applications.get")]
    ApplicationsGet { id: Uuid },
    #[serde(rename = "admin_access.issue")]
    AdminAccessIssue {},
    #[serde(rename = "admin_user.issue")]
    AdminUserIssue {},
    #[serde(rename = "realms.create")]
    RealmsCreate {
        #[schema(example = "partners")]
        name: String,
        #[schema(max_length = 100, example = "Acme Santé partners")]
        display_name: Option<String>,
    },
    #[serde(rename = "users.list")]
    UsersList {
        #[schema(minimum = 1, example = 1)]
        page: Option<u32>,
        #[schema(minimum = 1, maximum = 50, example = 25)]
        limit: Option<u32>,
        search: Option<String>,
    },
    #[serde(rename = "users.get")]
    UsersGet { id: Uuid },
    #[serde(rename = "users.create")]
    UsersCreate {
        #[schema(max_length = 254, example = "alice@acme.test")]
        email: String,
        #[schema(max_length = 100)]
        firstname: Option<String>,
        #[schema(max_length = 100)]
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
        #[schema(min_length = 1, max_length = 100, example = "Customer portal")]
        name: String,
        kind: ApplicationKindBody,
        #[schema(
            min_length = 1,
            max_length = 63,
            pattern = "^[a-z0-9][a-z0-9_-]{0,62}$",
            example = "customer-portal"
        )]
        client_id: String,
        #[schema(max_items = 10, example = json!(["https://portal.acme.test/callback"]))]
        redirect_uris: Option<Vec<String>>,
        #[schema(max_items = 10, example = json!(["https://portal.acme.test"]))]
        web_origins: Option<Vec<String>>,
    },
    #[serde(rename = "applications.update")]
    ApplicationsUpdate {
        id: Uuid,
        #[schema(min_length = 1, max_length = 100)]
        name: Option<String>,
        enabled: Option<bool>,
        consent_required: Option<bool>,
        require_pkce: Option<bool>,
        direct_access_grants_enabled: Option<bool>,
        oauth_device_code_grant_enabled: Option<bool>,
        #[serde(default, deserialize_with = "nullable")]
        #[schema(value_type = Option<i64>, minimum = 1, maximum = 2592000, nullable)]
        access_token_lifetime: Option<Option<i64>>,
        #[serde(default, deserialize_with = "nullable")]
        #[schema(value_type = Option<i64>, minimum = 1, maximum = 2592000, nullable)]
        refresh_token_lifetime: Option<Option<i64>>,
        #[serde(default, deserialize_with = "nullable")]
        #[schema(value_type = Option<i64>, minimum = 1, maximum = 2592000, nullable)]
        id_token_lifetime: Option<Option<i64>>,
        #[serde(default, deserialize_with = "nullable")]
        #[schema(value_type = Option<i64>, minimum = 1, maximum = 2592000, nullable)]
        temporary_token_lifetime: Option<Option<i64>>,
        #[serde(default, deserialize_with = "nullable")]
        #[schema(value_type = Option<String>, max_length = 2048, nullable)]
        backchannel_logout_uri: Option<Option<String>>,
        backchannel_logout_session_required: Option<bool>,
        #[schema(max_items = 10)]
        redirect_uris: Option<Vec<RedirectEntryBody>>,
        #[schema(max_items = 10)]
        post_logout_redirect_uris: Option<Vec<RedirectEntryBody>>,
        #[schema(max_items = 10)]
        web_origins: Option<Vec<String>>,
    },
    #[serde(rename = "applications.delete")]
    ApplicationsDelete { id: Uuid },
    #[serde(rename = "applications.reveal_secret")]
    ApplicationsRevealSecret { id: Uuid },
    #[serde(rename = "roles.list")]
    RolesList {
        #[schema(minimum = 1, example = 1)]
        page: Option<u32>,
        #[schema(minimum = 1, maximum = 50, example = 25)]
        limit: Option<u32>,
        search: Option<String>,
    },
    #[serde(rename = "roles.get")]
    RolesGet { id: Uuid },
    #[serde(rename = "roles.create")]
    RolesCreate {
        #[schema(min_length = 1, max_length = 100, example = "Auditor")]
        name: String,
        #[schema(max_length = 500, example = "Reads the audit trail")]
        description: Option<String>,
        #[schema(max_items = 100, example = json!(["audit:read"]))]
        permissions: Option<Vec<String>>,
    },
    #[serde(rename = "roles.update")]
    RolesUpdate {
        id: Uuid,
        #[schema(min_length = 1, max_length = 100)]
        name: Option<String>,
        #[serde(default, deserialize_with = "nullable")]
        #[schema(value_type = Option<String>, max_length = 500, nullable)]
        description: Option<Option<String>>,
        require_mfa: Option<bool>,
        #[schema(max_items = 100)]
        permissions: Option<Vec<String>>,
    },
    #[serde(rename = "roles.delete")]
    RolesDelete { id: Uuid },
    #[serde(rename = "organisations.list")]
    OrganisationsList {
        #[schema(minimum = 1, example = 1)]
        page: Option<u32>,
        #[schema(minimum = 1, maximum = 50, example = 25)]
        limit: Option<u32>,
        search: Option<String>,
    },
    #[serde(rename = "organisations.get")]
    OrganisationsGet { id: Uuid },
    #[serde(rename = "organisations.create")]
    OrganisationsCreate {
        #[schema(min_length = 1, max_length = 100, example = "Acme")]
        name: String,
        #[schema(
            max_length = 63,
            pattern = "^[a-z0-9][a-z0-9-]{0,62}$",
            example = "acme"
        )]
        alias: String,
        #[schema(max_length = 500, example = "A customer organisation")]
        description: Option<String>,
        #[schema(max_length = 253, example = "acme.com")]
        domain: Option<String>,
        enabled: Option<bool>,
        #[schema(max_length = 2048, example = "https://acme.com/callback")]
        redirect_url: Option<String>,
    },
    #[serde(rename = "organisations.update")]
    OrganisationsUpdate {
        id: Uuid,
        #[schema(min_length = 1, max_length = 100)]
        name: Option<String>,
        #[schema(max_length = 63, pattern = "^[a-z0-9][a-z0-9-]{0,62}$")]
        alias: Option<String>,
        #[serde(default, deserialize_with = "nullable")]
        #[schema(value_type = Option<String>, max_length = 500, nullable)]
        description: Option<Option<String>>,
        #[serde(default, deserialize_with = "nullable")]
        #[schema(value_type = Option<String>, max_length = 253, nullable)]
        domain: Option<Option<String>>,
        enabled: Option<bool>,
        #[serde(default, deserialize_with = "nullable")]
        #[schema(value_type = Option<String>, max_length = 2048, nullable)]
        redirect_url: Option<Option<String>>,
    },
    #[serde(rename = "organisations.delete")]
    OrganisationsDelete { id: Uuid },
    #[serde(rename = "email_templates.list")]
    EmailTemplatesList {
        #[schema(minimum = 1, example = 1)]
        page: Option<u32>,
        #[schema(minimum = 1, maximum = 50, example = 25)]
        limit: Option<u32>,
        search: Option<String>,
        #[schema(example = "magic_link")]
        email_type: Option<String>,
    },
    #[serde(rename = "email_templates.get")]
    EmailTemplatesGet { id: Uuid },
    #[serde(rename = "email_templates.variables")]
    EmailTemplatesVariables {
        #[schema(example = "reset_password")]
        email_type: String,
    },
    #[serde(rename = "email_templates.export")]
    EmailTemplatesExport {
        id: Uuid,
        #[schema(example = "mjml")]
        format: String,
    },
    #[serde(rename = "email_templates.create")]
    EmailTemplatesCreate {
        #[schema(min_length = 1, max_length = 100, example = "Welcome back")]
        name: String,
        #[schema(example = "magic_link")]
        email_type: String,
        #[schema(max_length = 262144)]
        mjml: Option<String>,
        #[schema(value_type = Option<Object>)]
        structure: Option<serde_json::Value>,
    },
    #[serde(rename = "email_templates.rename")]
    EmailTemplatesRename {
        id: Uuid,
        #[schema(min_length = 1, max_length = 100)]
        name: String,
    },
    #[serde(rename = "email_templates.update")]
    EmailTemplatesUpdate {
        id: Uuid,
        #[schema(min_length = 1, max_length = 100)]
        name: Option<String>,
        #[schema(value_type = Object)]
        structure: serde_json::Value,
    },
    #[serde(rename = "email_templates.delete")]
    EmailTemplatesDelete { id: Uuid },
    #[serde(rename = "portal_pages.get")]
    PortalPagesGet {
        theme_id: Uuid,
        #[schema(example = "login")]
        page_type: String,
    },
    #[serde(rename = "portal_pages.put")]
    PortalPagesPut {
        theme_id: Uuid,
        #[schema(example = "login")]
        page_type: String,
        #[schema(value_type = Vec<Object>)]
        tree: serde_json::Value,
    },
    #[serde(rename = "portal_themes.list")]
    PortalThemesList {},
    #[serde(rename = "portal_themes.get")]
    PortalThemesGet { theme_id: Uuid },
    #[serde(rename = "portal_themes.create")]
    PortalThemesCreate {
        #[schema(min_length = 1, max_length = 80, example = "Noel")]
        name: String,
        #[schema(value_type = Option<Object>)]
        tokens: Option<serde_json::Value>,
        copy_of: Option<Uuid>,
    },
    #[serde(rename = "portal_themes.update")]
    PortalThemesUpdate {
        theme_id: Uuid,
        #[schema(min_length = 1, max_length = 80)]
        name: Option<String>,
        #[schema(value_type = Option<Object>)]
        tokens: Option<serde_json::Value>,
        remove_dark_palette: Option<bool>,
    },
    #[serde(rename = "portal_themes.delete")]
    PortalThemesDelete { theme_id: Uuid },
    #[serde(rename = "portal_themes.activate")]
    PortalThemesActivate {
        theme_id: Uuid,
        #[schema(value_type = Option<Object>)]
        fill: Option<BTreeMap<String, serde_json::Value>>,
    },
    #[serde(rename = "portal_themes.deactivate")]
    PortalThemesDeactivate {},
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct IamRequestBody {
    #[schema(example = "master")]
    pub realm: String,
    pub operation: IamOperationBody,
    pub sealing_key: SealingJwk,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct IamRequestAccepted {
    pub data: IamRequestData,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct IamRequestData {
    pub request_id: Uuid,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct IamPending {
    pub status: &'static str,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct IamSealedResult {
    pub envelope: Envelope,
}

#[derive(Serialize, ToSchema, PartialEq)]
#[serde(untagged)]
pub enum IamResultResponse {
    Ready { data: IamSealedResult },
    Pending { data: IamPending },
}

fn refused(rejection: JsonRejection) -> ApiError {
    ApiError::BadRequest {
        reason: rejection.body_text(),
    }
}

fn bad_request(error: autharie_core::iam::IamError) -> ApiError {
    ApiError::BadRequest {
        reason: error.to_string(),
    }
}

fn strs(values: Option<&[String]>) -> Option<Vec<&str>> {
    values.map(|values| values.iter().map(String::as_str).collect())
}

fn entries(values: Option<&[RedirectEntryBody]>) -> Option<Vec<RedirectEntryInput<'_>>> {
    values.map(|values| {
        values
            .iter()
            .map(|entry| RedirectEntryInput {
                value: entry.value.as_str(),
                enabled: entry.enabled,
            })
            .collect()
    })
}

fn operation_from(body: IamOperationBody) -> Result<IamOperation, ApiError> {
    match body {
        IamOperationBody::UsersList {
            page,
            limit,
            search,
        } => IamOperation::users_list(page, limit, search.as_deref()).map_err(bad_request),
        IamOperationBody::UsersGet { id } => Ok(IamOperation::UsersGet { id }),
        IamOperationBody::UsersCreate {
            email,
            firstname,
            lastname,
        } => IamOperation::users_create(&email, firstname.as_deref(), lastname.as_deref())
            .map_err(bad_request),
        IamOperationBody::UsersSetEnabled { id, enabled } => {
            Ok(IamOperation::UsersSetEnabled { id, enabled })
        }
        IamOperationBody::UsersResetPassword { id } => Ok(IamOperation::UsersResetPassword { id }),
        IamOperationBody::UsersUnlock { id } => Ok(IamOperation::UsersUnlock { id }),
        IamOperationBody::UsersRevokeSessions { id } => {
            Ok(IamOperation::UsersRevokeSessions { id })
        }
        IamOperationBody::UsersDelete { id } => Ok(IamOperation::UsersDelete { id }),
        IamOperationBody::ApplicationsCreate {
            name,
            kind,
            client_id,
            redirect_uris,
            web_origins,
        } => {
            let redirect_uris = strs(redirect_uris.as_deref());
            let web_origins = strs(web_origins.as_deref());
            IamOperation::applications_create(
                &name,
                kind.into(),
                &client_id,
                redirect_uris.as_deref(),
                web_origins.as_deref(),
            )
            .map_err(bad_request)
        }
        IamOperationBody::ApplicationsUpdate {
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
            let redirect_uris = entries(redirect_uris.as_deref());
            let post_logout_redirect_uris = entries(post_logout_redirect_uris.as_deref());
            let web_origins = strs(web_origins.as_deref());
            IamOperation::applications_update(
                id,
                ApplicationUpdateInput {
                    name: name.as_deref(),
                    enabled,
                    consent_required,
                    require_pkce,
                    direct_access_grants_enabled,
                    oauth_device_code_grant_enabled,
                    access_token_lifetime,
                    refresh_token_lifetime,
                    id_token_lifetime,
                    temporary_token_lifetime,
                    backchannel_logout_uri: backchannel_logout_uri
                        .as_ref()
                        .map(|uri| uri.as_deref()),
                    backchannel_logout_session_required,
                    redirect_uris: redirect_uris.as_deref(),
                    post_logout_redirect_uris: post_logout_redirect_uris.as_deref(),
                    web_origins: web_origins.as_deref(),
                },
            )
            .map_err(bad_request)
        }
        IamOperationBody::ApplicationsDelete { id } => Ok(IamOperation::ApplicationsDelete { id }),
        IamOperationBody::ApplicationsRevealSecret { id } => {
            Ok(IamOperation::ApplicationsRevealSecret { id })
        }
        IamOperationBody::RolesList {
            page,
            limit,
            search,
        } => IamOperation::roles_list(page, limit, search.as_deref()).map_err(bad_request),
        IamOperationBody::RolesGet { id } => Ok(IamOperation::RolesGet { id }),
        IamOperationBody::RolesCreate {
            name,
            description,
            permissions,
        } => {
            let permissions = strs(permissions.as_deref());
            IamOperation::roles_create(&name, description.as_deref(), permissions.as_deref())
                .map_err(bad_request)
        }
        IamOperationBody::RolesUpdate {
            id,
            name,
            description,
            require_mfa,
            permissions,
        } => {
            let permissions = strs(permissions.as_deref());
            IamOperation::roles_update(
                id,
                RoleUpdateInput {
                    name: name.as_deref(),
                    description: description.as_ref().map(|text| text.as_deref()),
                    require_mfa,
                    permissions: permissions.as_deref(),
                },
            )
            .map_err(bad_request)
        }
        IamOperationBody::RolesDelete { id } => Ok(IamOperation::RolesDelete { id }),
        IamOperationBody::OrganisationsList {
            page,
            limit,
            search,
        } => IamOperation::organisations_list(page, limit, search.as_deref()).map_err(bad_request),
        IamOperationBody::OrganisationsGet { id } => Ok(IamOperation::OrganisationsGet { id }),
        IamOperationBody::OrganisationsCreate {
            name,
            alias,
            description,
            domain,
            enabled,
            redirect_url,
        } => IamOperation::organisations_create(
            &name,
            &alias,
            description.as_deref(),
            domain.as_deref(),
            enabled,
            redirect_url.as_deref(),
        )
        .map_err(bad_request),
        IamOperationBody::OrganisationsUpdate {
            id,
            name,
            alias,
            description,
            domain,
            enabled,
            redirect_url,
        } => IamOperation::organisations_update(
            id,
            OrganisationUpdateInput {
                name: name.as_deref(),
                alias: alias.as_deref(),
                description: description.as_ref().map(|text| text.as_deref()),
                domain: domain.as_ref().map(|text| text.as_deref()),
                enabled,
                redirect_url: redirect_url.as_ref().map(|text| text.as_deref()),
            },
        )
        .map_err(bad_request),
        IamOperationBody::OrganisationsDelete { id } => {
            Ok(IamOperation::OrganisationsDelete { id })
        }
        IamOperationBody::EmailTemplatesList {
            page,
            limit,
            search,
            email_type,
        } => IamOperation::email_templates_list(
            page,
            limit,
            search.as_deref(),
            email_type.as_deref(),
        )
        .map_err(bad_request),
        IamOperationBody::EmailTemplatesGet { id } => Ok(IamOperation::EmailTemplatesGet { id }),
        IamOperationBody::EmailTemplatesVariables { email_type } => {
            IamOperation::email_templates_variables(&email_type).map_err(bad_request)
        }
        IamOperationBody::EmailTemplatesExport { id, format } => {
            IamOperation::email_templates_export(id, &format).map_err(bad_request)
        }
        IamOperationBody::EmailTemplatesCreate {
            name,
            email_type,
            mjml,
            structure,
        } => IamOperation::email_templates_create(
            &name,
            &email_type,
            mjml.as_deref(),
            structure.as_ref(),
        )
        .map_err(bad_request),
        IamOperationBody::EmailTemplatesRename { id, name } => {
            IamOperation::email_templates_rename(id, &name).map_err(bad_request)
        }
        IamOperationBody::EmailTemplatesUpdate {
            id,
            name,
            structure,
        } => IamOperation::email_templates_update(id, name.as_deref(), &structure)
            .map_err(bad_request),
        IamOperationBody::EmailTemplatesDelete { id } => {
            Ok(IamOperation::EmailTemplatesDelete { id })
        }
        IamOperationBody::PortalPagesGet {
            theme_id,
            page_type,
        } => IamOperation::portal_pages_get(theme_id, &page_type).map_err(bad_request),
        IamOperationBody::PortalPagesPut {
            theme_id,
            page_type,
            tree,
        } => IamOperation::portal_pages_put(theme_id, &page_type, &tree).map_err(bad_request),
        IamOperationBody::PortalThemesList {} => Ok(IamOperation::PortalThemesList),
        IamOperationBody::PortalThemesGet { theme_id } => {
            Ok(IamOperation::PortalThemesGet { theme_id })
        }
        IamOperationBody::PortalThemesCreate {
            name,
            tokens,
            copy_of,
        } => {
            IamOperation::portal_themes_create(&name, tokens.as_ref(), copy_of).map_err(bad_request)
        }
        IamOperationBody::PortalThemesUpdate {
            theme_id,
            name,
            tokens,
            remove_dark_palette,
        } => IamOperation::portal_themes_update(
            theme_id,
            name.as_deref(),
            tokens.as_ref(),
            remove_dark_palette,
        )
        .map_err(bad_request),
        IamOperationBody::PortalThemesDelete { theme_id } => {
            Ok(IamOperation::PortalThemesDelete { theme_id })
        }
        IamOperationBody::PortalThemesActivate { theme_id, fill } => {
            let fill = fill
                .iter()
                .flatten()
                .map(|(page_type, tree)| (page_type.as_str(), tree))
                .collect::<Vec<_>>();
            IamOperation::portal_themes_activate(theme_id, &fill).map_err(bad_request)
        }
        IamOperationBody::PortalThemesDeactivate {} => Ok(IamOperation::PortalThemesDeactivate),
        IamOperationBody::ApplicationsList {
            page,
            limit,
            search,
        } => IamOperation::applications_list(page, limit, search.as_deref()).map_err(|error| {
            ApiError::BadRequest {
                reason: error.to_string(),
            }
        }),
        IamOperationBody::ApplicationsGet { id } => Ok(IamOperation::ApplicationsGet { id }),
        IamOperationBody::AdminAccessIssue {} => Ok(IamOperation::AdminAccessIssue),
        IamOperationBody::AdminUserIssue {} => Ok(IamOperation::AdminUserIssue),
        IamOperationBody::RealmsCreate { name, display_name } => {
            IamOperation::realms_create(&name, display_name.as_deref()).map_err(|error| {
                ApiError::BadRequest {
                    reason: error.to_string(),
                }
            })
        }
    }
}

fn input_from(body: IamRequestBody) -> Result<IamInput, ApiError> {
    Ok(IamInput::parse(
        &body.realm,
        operation_from(body.operation)?,
        body.sealing_key,
    )?)
}

#[utoipa::path(
    post,
    path = "/{organisation_id}/deployments/{deployment_id}/iam/requests",
    summary = "ask the data plane for one operation on one realm",
    tag = "iam",
    description = "Records one named operation (`applications.list`, `applications.get`, `admin_access.issue`, `admin_user.issue`, `realms.create`, `users.list`, `users.get`, `users.create`, `users.set_enabled`, `users.reset_password`, `users.unlock`, `users.revoke_sessions`, `users.delete`, `applications.create`, `applications.update`, `applications.delete`, `applications.reveal_secret`, `roles.list`, `roles.get`, `roles.create`, `roles.update`, `roles.delete`, `organisations.list`, `organisations.get`, `organisations.create`, `organisations.update`, `organisations.delete`, `email_templates.list`, `email_templates.get`, `email_templates.variables`, `email_templates.export`, `email_templates.create`, `email_templates.rename`, `email_templates.update`, `email_templates.delete`, `portal_pages.get`, `portal_pages.put`, `portal_themes.list`, `portal_themes.get`, `portal_themes.create`, `portal_themes.update`, `portal_themes.delete`, `portal_themes.activate`, `portal_themes.deactivate`) on one realm of a FerrisKey deployment and hands it to the data plane, which runs it and reports the answer sealed to `sealing_key`, a public RSA JWK (RSA-OAEP-256, at least 2048 bits) the browser generated for this request. Poll `GET /iam/requests/{request_id}` for the answer. The request is audited (who, operation type, realm, request id), never its parameters or its result. A deployment holds at most 10 requests not yet collected or expired. `admin_access.issue` takes no parameters, works in realm `master` only, and answers a new `{ client_id, client_secret }` for the deployment's FerrisKey, replacing the previous one. `admin_user.issue` takes no parameters, works in realm `master` only, refuses API clients, and answers `{ username, password }`: the caller's own email as an administrator of the deployment's FerrisKey, created if missing, with a new temporary password to change at first sign-in. `realms.create` takes a `name` (1 to 100 letters, digits, `-` or `_`, not already a realm of the deployment) and an optional `display_name` (trimmed, 1 to 100 characters, blank means none), works in realm `master` only, and answers `{ name, id }` of the new, empty realm. The `users.*` operations work in any realm. `users.list` takes `page`, `limit` (1 to 50, default 25) and `search` like `applications.list` and answers `{ items, next_page? }`; `users.get` takes an `id` and answers the user with `required_actions` and `sessions`; `users.create` takes an `email` and optional `firstname` and `lastname` and answers `{ id, username, temporary_password }`; `users.set_enabled` takes an `id` and `enabled` and answers `{ id }`; `users.reset_password` takes an `id` and answers `{ id, temporary_password }`; `users.unlock` and `users.delete` take an `id` and answer `{ id }`; `users.revoke_sessions` takes an `id` and answers `{ id, revoked }`. The `applications.create`, `applications.update` and `applications.delete` operations work in any realm. `applications.create` takes a `name` (1 to 100 characters), a `kind` (`spa`, `native`, `web` or `m2m`), a required `client_id` chosen by the caller (`[a-z0-9][a-z0-9_-]{0,62}`; refused with a 400 when absent or invalid; an already used client ID is refused by the data plane unless it is the re-run of the same request), `redirect_uris` (at most 10, absolute, no fragment, `https` or `http` on localhost or loopback, a custom scheme for `native` only; optional for `spa`, `native` and `web`, an application with none cannot sign anyone in until some are added with `applications.update`; refused when non-empty for `m2m`) and `web_origins` (at most 10, `scheme://host[:port]`, refused for `m2m`), and answers `{ id, client_id, client_secret? }`, the secret only for `web` and `m2m` applications, shown once. `applications.update` takes an `id` and at least one of `name`, `enabled`, `consent_required`, `require_pkce`, `direct_access_grants_enabled`, `oauth_device_code_grant_enabled`, `access_token_lifetime`, `refresh_token_lifetime`, `id_token_lifetime`, `temporary_token_lifetime` (integer seconds from 1 to 2592000, or `null` to go back to the realm default), `backchannel_logout_uri` (an absolute `https` URI, or `http` on localhost or loopback, at most 2048 characters, or `null` to clear), `backchannel_logout_session_required`, `redirect_uris` and `post_logout_redirect_uris` (at most 10 `{ value, enabled? }` entries, `enabled` defaults to true) and `web_origins` (at most 10 strings); a list replaces the whole set; the kind and the client id never change; it answers `{ id }`. `applications.delete` takes an `id` and answers `{ id }`; an application managed by Autharie cannot be deleted. `applications.reveal_secret` takes an `id` and answers `{ client_secret }`, sealed; a public application has no secret and the request fails. The `roles.*` operations work in any realm and manage realm roles only: a role that belongs to a client is neither listed nor readable nor changeable. `roles.list` takes `page`, `limit` (1 to 50, default 25) and `search` and answers `{ items, next_page? }` of `{ id, name, description, permissions, require_mfa, created_at }` (a page can hold fewer than `limit` items); `roles.get` takes an `id` and answers the same plus `updated_at`; `roles.create` takes a `name` (1 to 100 characters), an optional `description` (at most 500 characters) and optional `permissions` (at most 100, each 1 to 64 characters of `[A-Za-z0-9_.:-]`, repeats collapse; an unknown permission is refused by the data plane) and answers `{ id }`; `roles.update` takes an `id` and at least one of `name`, `description` (`null` clears it), `require_mfa` and `permissions` (replaces the whole set) and answers `{ id }`; `roles.delete` takes an `id` and answers `{ id }`. The `organisations.*` operations work in any realm on the realm's organisations; their members, attributes and groups are not managed here. `organisations.list` takes `page`, `limit` (1 to 50, default 25) and `search` and answers `{ items, next_page? }` of `{ id, name, alias, description, domain, enabled, redirect_url, created_at }` (absent text fields are empty strings); `organisations.get` takes an `id` and answers the same plus `updated_at`; `organisations.create` takes a `name` (1 to 100 characters), an `alias` (`[a-z0-9][a-z0-9-]{0,62}`, the stable URL-safe identifier), an optional `description` (at most 500 characters), `domain` (a hostname of at most 253 characters, lowercased), `enabled` (default true) and `redirect_url` (an absolute `https` URL, or `http` on localhost or loopback, at most 2048 characters, no fragment) and answers `{ id }`; an alias already taken in the realm is refused by the data plane, while several organisations may share a domain; `organisations.update` takes an `id` and at least one of `name`, `alias`, `description`, `domain` and `redirect_url` (`null` clears each of these three), `enabled`, leaves the other fields as they are, and answers `{ id }`; `organisations.delete` takes an `id` and answers `{ id }`. The `email_templates.*` operations work in any realm on the realm's email templates, of type `reset_password`, `magic_link` or `email_verification`. `email_templates.list` takes `page`, `limit` (1 to 50, default 25), `search` and `email_type` and answers `{ items, next_page? }` of `{ id, name, email_type, created_at, updated_at }`; `email_templates.get` takes an `id` and answers the same plus `mjml` (the rendered markup) and `structure` (the builder JSON); `email_templates.variables` takes an `email_type` and answers `{ variables }`, the names a template of that type can use; `email_templates.export` takes an `id` and a `format` (`json` or `mjml`) and answers `{ format, content }`, `content` being the exported file as a string; `email_templates.create` takes a `name` (1 to 100 characters), an `email_type` and exactly one of `mjml` (at most 256 KiB) or `structure` (a JSON object of at most 256 KiB) and answers `{ id }`; `email_templates.rename` takes an `id` and a `name`, keeps the template body unchanged and answers `{ id }`; `email_templates.update` takes an `id`, a `structure` (a JSON object of at most 256 KiB) and an optional `name`, replaces the template body and answers `{ id }`; `email_templates.delete` takes an `id` and answers `{ id }`. The `portal_themes.*` and `portal_pages.*` operations work in any realm on the portal themes FerrisKey stores and validates; a theme is a name, its tokens and 14 pages, one theme of the realm is live, and no operation targets the live theme implicitly. The page types are `login`, `register`, `totp`, `forgot_password`, `reset_password`, `magic_link_request`, `magic_link_verify`, `verify_email`, `email_verified`, `totp_setup`, `device_verify`, `device_verified`, `consent` and `account_chooser`. `portal_themes.list` takes no parameters and answers `{ active_theme_id, items }`, `active_theme_id` being null when no theme is live, of `{ id, name, tokens, live, customised_pages }`, `tokens` being FerrisKey's stored config and `customised_pages` the page types that hold a non-empty tree. `portal_themes.get` takes a `theme_id` and answers the whole theme in one answer, `{ id, name, tokens, live, customised_pages, pages, omitted_pages }`: `pages` maps a page type to its tree for every customised page, in page type order, while the trees together stay under 400 KiB, and `omitted_pages` lists the customised pages left out of `pages` (read each with `portal_pages.get`); `customised_pages` always lists every customised page; an unknown theme is refused. `portal_themes.create` takes a `name` (trimmed, 1 to 80 characters, unique in the realm ignoring case; a realm holds at most 10 themes), optional `tokens` (theme tokens, validated like the control plane's) and optional `copy_of` (a theme id whose tokens, layout and non-empty pages are copied; `tokens` replaces the copied tokens) and answers `{ id }`. `portal_themes.update` takes a `theme_id` and at least one of `name`, `tokens` (a partial set of theme tokens merged key by key into the stored ones; keys not sent are kept) and `remove_dark_palette` (not allowed together with `tokens.darkColors`) and answers `{ id }`. `portal_themes.delete` takes a `theme_id` and answers `{ id }`; the live theme cannot be deleted. `portal_themes.activate` takes a `theme_id` and an optional `fill`, an object of page type to tree (a JSON array of at most 128 KiB); each filled page that has no tree yet in the theme is stored from `fill` before the theme goes live, a page that already has a tree is never overwritten, and FerrisKey refuses the activation when a page misses a required block; it answers `{ id }`. `portal_themes.deactivate` takes no parameters, goes back to FerrisKey's built-in pages and answers `{}`; a FerrisKey without this route refuses it. `portal_pages.get` takes a `theme_id` and a `page_type` and answers `{ page_type, tree }`, `tree` being `[]` when the theme holds none; `portal_pages.put` takes a `theme_id`, a `page_type` and a `tree` (a JSON array of at most 128 KiB, refused by FerrisKey when unsafe or incomplete), changes that page of that theme only, and answers `{ page_type }`. Reads (`applications.list`, `applications.get`, `users.list`, `users.get`, `roles.list`, `roles.get`, `organisations.list`, `organisations.get`, `email_templates.list`, `email_templates.get`, `email_templates.variables`, `email_templates.export`, `portal_themes.list`, `portal_themes.get`, `portal_pages.get`) require VIEW_INSTANCES; the other operations, `applications.reveal_secret` included, require MANAGE_INSTANCES.",
    params(IamRequestsRoute),
    request_body = IamRequestBody,
    responses(
        (status = 202, description = "Accepted", body = IamRequestAccepted),
        (status = 400, description = "An unknown operation, a field, the realm or the sealing key is not valid", body = ApiError),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not view this deployment", body = ApiError),
        (status = 404, description = "No such deployment", body = ApiError),
        (status = 409, description = "The deployment is not a FerrisKey one", body = ApiError),
        (status = 429, description = "The deployment already holds 10 requests not yet collected or expired", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn create_iam_request_handler(
    IamRequestsRoute {
        organisation_id,
        deployment_id,
    }: IamRequestsRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    body: Result<Json<IamRequestBody>, JsonRejection>,
) -> Result<Response<IamRequestAccepted>, ApiError> {
    let Json(body) = body.map_err(refused)?;
    let input = input_from(body)?;

    let request_id = state
        .service
        .ask_iam(
            identity,
            OrganisationId(organisation_id),
            DeploymentId(deployment_id),
            input,
        )
        .await?;

    Ok(Response::Accepted(IamRequestAccepted {
        data: IamRequestData { request_id },
    }))
}

#[utoipa::path(
    get,
    path = "/{organisation_id}/deployments/{deployment_id}/iam/requests/{request_id}",
    summary = "collect the sealed answer of an IAM request",
    tag = "iam",
    description = "202 while the data plane has not answered; 200 with the envelope the first time it is ready, then 410; 404 when the request is unknown, was asked by somebody else, or expired (5 minutes after it was asked); 422 with the data plane's message when the request failed. The envelope is `{ v, alg, ek, iv, ct }`: an AES-256-GCM ciphertext (AAD = the request id) whose key is sealed with RSA-OAEP-256 to the key sent with the request, base64url without padding. Requires VIEW_INSTANCES.",
    params(IamRequestRoute),
    responses(
        (status = 200, description = "The sealed answer", body = IamResultResponse),
        (status = 202, description = "Not ready yet", body = IamResultResponse),
        (status = 401, description = "Unauthorized", body = ApiError),
        (status = 403, description = "The caller may not view this deployment", body = ApiError),
        (status = 404, description = "Unknown or expired request", body = ApiError),
        (status = 410, description = "Already collected", body = ApiError),
        (status = 422, description = "The request failed; `message` says why", body = ApiError),
        (status = 500, description = "Internal Server Error", body = ApiError)
    ),
    security(("bearer_auth" = []))
)]
pub async fn get_iam_request_handler(
    IamRequestRoute {
        organisation_id,
        deployment_id,
        request_id,
    }: IamRequestRoute,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Response<IamResultResponse>, ApiError> {
    let fetched = state
        .service
        .poll_iam(
            identity,
            OrganisationId(organisation_id),
            DeploymentId(deployment_id),
            request_id,
        )
        .await?;

    Ok(match fetched {
        IamFetch::Ready(envelope) => Response::OK(IamResultResponse::Ready {
            data: IamSealedResult { envelope },
        }),
        IamFetch::Pending => Response::Accepted(IamResultResponse::Pending {
            data: IamPending { status: "pending" },
        }),
    })
}

#[cfg(test)]
mod tests {
    use axum::{http::StatusCode, response::IntoResponse};
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use serde_json::{Value, json};

    use super::*;

    fn status_of(error: ApiError) -> StatusCode {
        error.into_response().status()
    }

    fn key() -> Value {
        let mut modulus = vec![0xffu8; 256];
        modulus[255] = 0xfd;
        json!({
            "kty": "RSA",
            "alg": "RSA-OAEP-256",
            "e": "AQAB",
            "n": URL_SAFE_NO_PAD.encode(modulus),
        })
    }

    fn body(operation: Value) -> Value {
        json!({ "realm": "master", "operation": operation, "sealing_key": key() })
    }

    fn read(value: Value) -> Result<IamInput, ApiError> {
        input_from(serde_json::from_value(value).expect("a body"))
    }

    #[test]
    fn a_list_without_parameters_is_read_with_its_defaults() {
        let input = read(body(json!({ "type": "applications.list" }))).expect("accepted");

        assert_eq!(
            input.operation,
            IamOperation::applications_list(None, None, None).unwrap()
        );
        assert_eq!(input.realm.as_str(), "master");
    }

    #[test]
    fn a_list_carries_its_page_limit_and_search() {
        let input = read(body(json!({
            "type": "applications.list", "page": 2, "limit": 50, "search": " web "
        })))
        .expect("accepted");

        assert_eq!(
            input.operation,
            IamOperation::applications_list(Some(2), Some(50), Some("web")).unwrap()
        );
    }

    #[test]
    fn a_get_names_one_application() {
        let id = Uuid::new_v4();
        let input = read(body(json!({ "type": "applications.get", "id": id }))).expect("accepted");

        assert_eq!(input.operation, IamOperation::ApplicationsGet { id });
    }

    #[test]
    fn issuing_admin_access_takes_no_parameters() {
        let input = read(body(json!({ "type": "admin_access.issue" }))).expect("accepted");

        assert_eq!(input.operation, IamOperation::AdminAccessIssue);
        assert_eq!(input.realm.as_str(), "master");
        assert!(
            serde_json::from_value::<IamRequestBody>(body(
                json!({ "type": "admin_access.issue", "client_id": "x" })
            ))
            .is_err()
        );
    }

    #[test]
    fn issuing_an_admin_user_takes_no_parameters() {
        let input = read(body(json!({ "type": "admin_user.issue" }))).expect("accepted");

        assert_eq!(input.operation, IamOperation::AdminUserIssue);
        assert!(
            serde_json::from_value::<IamRequestBody>(body(
                json!({ "type": "admin_user.issue", "email": "someone@else.test" })
            ))
            .is_err()
        );
    }

    #[test]
    fn spec_realms_create_r1_creating_a_realm_reads_its_name_and_an_optional_display_name() {
        let input = read(body(json!({
            "type": "realms.create", "name": "partners", "display_name": " Acme "
        })))
        .expect("accepted");

        assert_eq!(
            input.operation,
            IamOperation::realms_create("partners", Some("Acme")).unwrap()
        );
        assert_eq!(
            read(body(
                json!({ "type": "realms.create", "name": "p", "display_name": "  " })
            ))
            .expect("accepted")
            .operation,
            IamOperation::realms_create("p", None).unwrap()
        );
    }

    #[test]
    fn spec_realms_create_r3_creating_a_realm_refuses_a_bad_name_display_name_or_field() {
        for operation in [
            json!({ "type": "realms.create", "name": "a/b" }),
            json!({ "type": "realms.create", "name": "" }),
            json!({ "type": "realms.create", "name": "p", "display_name": "a".repeat(101) }),
            json!({ "type": "realms.create", "name": "p", "display_name": "a\nb" }),
        ] {
            let error = read(body(operation.clone())).expect_err("refused");
            assert_eq!(status_of(error), StatusCode::BAD_REQUEST, "{operation}");
        }
        for operation in [
            json!({ "type": "realms.create" }),
            json!({ "type": "realms.create", "name": "p", "copy_from": "master" }),
        ] {
            assert!(
                serde_json::from_value::<IamRequestBody>(body(operation.clone())).is_err(),
                "{operation}"
            );
        }
    }

    #[test]
    fn spec_iam_5_an_operation_that_does_not_exist_is_not_read() {
        for operation in [
            json!({ "type": "applications.remove", "id": Uuid::new_v4() }),
            json!({ "type": "GET /realms/master/clients" }),
            json!({ "type": "applications.get" }),
            json!({ "type": "applications.get", "id": "not-a-uuid" }),
            json!({ "type": "applications.list", "path": "/admin" }),
            json!({ "type": "applications.list", "id": Uuid::new_v4() }),
            json!({}),
        ] {
            assert!(
                serde_json::from_value::<IamRequestBody>(body(operation.clone())).is_err(),
                "{operation}"
            );
        }
    }

    #[test]
    fn spec_iam_5_a_page_or_limit_out_of_range_is_a_400() {
        for operation in [
            json!({ "type": "applications.list", "page": 0 }),
            json!({ "type": "applications.list", "limit": 0 }),
            json!({ "type": "applications.list", "limit": 51 }),
            json!({ "type": "applications.list", "search": "a".repeat(101) }),
        ] {
            assert_eq!(
                status_of(read(body(operation)).expect_err("refused")),
                StatusCode::BAD_REQUEST
            );
        }
    }

    #[test]
    fn spec_iam_6_a_weak_or_wrong_key_is_a_400() {
        let operation = json!({ "type": "applications.list" });
        let mut weak = body(operation.clone());
        weak["sealing_key"]["n"] = json!(URL_SAFE_NO_PAD.encode(vec![0xffu8; 255]));
        let mut ec = body(operation.clone());
        ec["sealing_key"] = json!({ "kty": "EC", "alg": "ES256", "n": "AA", "e": "AQAB" });
        let mut private = body(operation);
        private["sealing_key"]["d"] = json!("AAAA");

        for bad in [weak, ec, private] {
            assert_eq!(
                status_of(read(bad).expect_err("refused")),
                StatusCode::BAD_REQUEST
            );
        }
    }

    #[test]
    fn a_bad_realm_is_a_400() {
        let mut bad = body(json!({ "type": "applications.list" }));
        bad["realm"] = json!("a/b");

        assert_eq!(
            status_of(read(bad).expect_err("refused")),
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn an_unknown_field_is_not_read() {
        let mut extra = body(json!({ "type": "applications.list" }));
        extra["path"] = json!("/admin/realms");

        assert!(serde_json::from_value::<IamRequestBody>(extra).is_err());
    }

    #[test]
    fn a_pending_answer_says_so_under_data() {
        let pending = serde_json::to_value(IamResultResponse::Pending {
            data: IamPending { status: "pending" },
        })
        .unwrap();

        assert_eq!(pending, json!({ "data": { "status": "pending" } }));
    }

    #[test]
    fn spec_iam_users_1_a_users_list_without_parameters_defaults_to_page_1_limit_25() {
        let input = read(body(json!({ "type": "users.list" }))).expect("accepted");

        assert_eq!(
            input.operation,
            IamOperation::users_list(None, None, None).unwrap()
        );
    }

    #[test]
    fn spec_iam_users_2_each_users_body_is_read() {
        let id = Uuid::new_v4();
        let cases = [
            (
                json!({ "type": "users.get", "id": id }),
                IamOperation::UsersGet { id },
            ),
            (
                json!({ "type": "users.create", "email": "a@b.test", "firstname": "Al" }),
                IamOperation::users_create("a@b.test", Some("Al"), None).unwrap(),
            ),
            (
                json!({ "type": "users.set_enabled", "id": id, "enabled": false }),
                IamOperation::UsersSetEnabled { id, enabled: false },
            ),
            (
                json!({ "type": "users.reset_password", "id": id }),
                IamOperation::UsersResetPassword { id },
            ),
            (
                json!({ "type": "users.unlock", "id": id }),
                IamOperation::UsersUnlock { id },
            ),
            (
                json!({ "type": "users.revoke_sessions", "id": id }),
                IamOperation::UsersRevokeSessions { id },
            ),
            (
                json!({ "type": "users.delete", "id": id }),
                IamOperation::UsersDelete { id },
            ),
        ];

        for (operation, expected) in cases {
            assert_eq!(
                read(body(operation.clone())).expect("accepted").operation,
                expected,
                "{operation}"
            );
        }
    }

    #[test]
    fn spec_iam_users_3_unknown_fields_bad_ids_and_limits_are_refused() {
        let id = Uuid::new_v4();
        for operation in [
            json!({ "type": "users.list", "path": "/x" }),
            json!({ "type": "users.get", "id": id, "extra": 1 }),
            json!({ "type": "users.get", "id": "not-a-uuid" }),
            json!({ "type": "users.delete", "id": "not-a-uuid" }),
            json!({ "type": "users.set_enabled", "id": id }),
            json!({ "type": "users.set_enabled", "id": id, "enabled": "yes" }),
            json!({ "type": "users.create" }),
            json!({ "type": "users.create", "email": "a@b.test", "password": "x" }),
            json!({ "type": "users.unlock", "id": id, "enabled": true }),
        ] {
            assert!(
                serde_json::from_value::<IamRequestBody>(body(operation.clone())).is_err(),
                "{operation}"
            );
        }
        for operation in [
            json!({ "type": "users.list", "limit": 51 }),
            json!({ "type": "users.list", "limit": 0 }),
            json!({ "type": "users.list", "page": 0 }),
            json!({ "type": "users.create", "email": "" }),
            json!({ "type": "users.create", "email": "a@b.test", "lastname": "a\nb" }),
        ] {
            assert_eq!(
                status_of(read(body(operation)).expect_err("refused")),
                StatusCode::BAD_REQUEST
            );
        }
    }

    #[test]
    fn spec_iam_applications_1_each_application_body_is_accepted() {
        let id = Uuid::new_v4();

        let created = read(body(json!({
            "type": "applications.create", "name": " Portal ", "kind": "spa",
            "client_id": "portal", "redirect_uris": ["https://p.test/cb"],
            "web_origins": ["https://p.test"]
        })))
        .expect("accepted")
        .operation;
        assert_eq!(
            created,
            IamOperation::applications_create(
                "Portal",
                ApplicationKind::Spa,
                "portal",
                Some(&["https://p.test/cb"]),
                Some(&["https://p.test"]),
            )
            .unwrap()
        );

        assert_eq!(
            read(body(json!({
                "type": "applications.update", "id": id, "enabled": false,
                "redirect_uris": []
            })))
            .expect("accepted")
            .operation,
            IamOperation::applications_update(
                id,
                ApplicationUpdateInput {
                    enabled: Some(false),
                    redirect_uris: Some(&[]),
                    ..Default::default()
                }
            )
            .unwrap()
        );
        assert_eq!(
            read(body(json!({ "type": "applications.delete", "id": id })))
                .expect("accepted")
                .operation,
            IamOperation::ApplicationsDelete { id }
        );
    }

    #[test]
    fn spec_iam_applications_1_unknown_fields_kinds_and_ids_are_not_read() {
        let id = Uuid::new_v4();
        for operation in [
            json!({ "type": "applications.create", "name": "A", "kind": "spa", "scopes": [] }),
            json!({ "type": "applications.create", "name": "A", "kind": "mcp" }),
            json!({ "type": "applications.create", "name": "A", "kind": "SPA" }),
            json!({ "type": "applications.create", "name": "A", "kind": "m2m" }),
            json!({ "type": "applications.create", "name": "A", "kind": "spa", "redirect_uris": [] }),
            json!({ "type": "applications.create", "name": "A", "client_id": "a" }),
            json!({ "type": "applications.create", "kind": "m2m", "client_id": "a" }),
            json!({ "type": "applications.update", "id": "not-a-uuid", "enabled": true }),
            json!({ "type": "applications.update", "id": id, "kind": "web" }),
            json!({ "type": "applications.update", "id": id, "client_id": "x" }),
            json!({ "type": "applications.delete", "id": "not-a-uuid" }),
            json!({ "type": "applications.delete", "id": id, "force": true }),
        ] {
            assert!(
                serde_json::from_value::<IamRequestBody>(body(operation.clone())).is_err(),
                "{operation}"
            );
        }
    }

    #[test]
    fn spec_iam_applications_1_invalid_application_input_is_a_400() {
        let id = Uuid::new_v4();
        let redirect = json!(["https://p.test/cb"]);
        for operation in [
            json!({ "type": "applications.create", "name": "a".repeat(101), "kind": "m2m", "client_id": "a" }),
            json!({ "type": "applications.create", "name": " ", "kind": "m2m", "client_id": "a" }),
            json!({ "type": "applications.create", "name": "a\nb", "kind": "m2m", "client_id": "a" }),
            json!({ "type": "applications.create", "name": "A", "kind": "m2m", "client_id": "Bad Id" }),
            json!({ "type": "applications.create", "name": "A", "kind": "m2m", "client_id": "" }),
            json!({ "type": "applications.create", "name": "A", "kind": "spa", "client_id": "a", "redirect_uris": ["not a uri"] }),
            json!({ "type": "applications.create", "name": "A", "kind": "spa", "client_id": "a", "redirect_uris": ["https://p.test/cb#x"] }),
            json!({ "type": "applications.create", "name": "A", "kind": "spa", "client_id": "a", "redirect_uris": ["http://p.test/cb"] }),
            json!({ "type": "applications.create", "name": "A", "kind": "web", "client_id": "a", "redirect_uris": ["myapp://cb"] }),
            json!({ "type": "applications.create", "name": "A", "kind": "m2m", "client_id": "a", "redirect_uris": redirect }),
            json!({ "type": "applications.create", "name": "A", "kind": "m2m", "client_id": "a", "web_origins": ["https://p.test"] }),
            json!({ "type": "applications.create", "name": "A", "kind": "spa", "client_id": "a", "redirect_uris": redirect, "web_origins": ["https://p.test/"] }),
            json!({ "type": "applications.create", "name": "A", "kind": "web", "client_id": "a", "redirect_uris": (0..11).map(|i| format!("https://a{i}.test/cb")).collect::<Vec<_>>() }),
            json!({ "type": "applications.update", "id": id }),
            json!({ "type": "applications.update", "id": id, "name": "" }),
            json!({ "type": "applications.update", "id": id, "redirect_uris": [{ "value": "nope" }] }),
            json!({ "type": "applications.update", "id": id, "web_origins": ["https://p.test/x"] }),
        ] {
            assert_eq!(
                status_of(read(body(operation.clone())).expect_err("refused")),
                StatusCode::BAD_REQUEST,
                "{operation}"
            );
        }
        for kind in ["spa", "native", "web"] {
            assert!(
                read(body(json!({
                    "type": "applications.create", "name": "A", "kind": kind,
                    "client_id": "a"
                })))
                .is_ok(),
                "{kind}"
            );
        }
        assert!(
            read(body(json!({
                "type": "applications.create", "name": "A", "kind": "native", "client_id": "a",
                "redirect_uris": ["myapp://cb"]
            })))
            .is_ok()
        );
    }
    #[test]
    fn spec_iam_application_detail_1_each_new_update_field_is_accepted() {
        let id = Uuid::new_v4();

        let read_update = |extra: Value| {
            let mut operation = json!({ "type": "applications.update", "id": id });
            for (key, value) in extra.as_object().unwrap() {
                operation[key] = value.clone();
            }
            read(body(operation)).map(|input| input.operation)
        };

        assert_eq!(
            read_update(json!({
                "consent_required": true,
                "require_pkce": false,
                "direct_access_grants_enabled": true,
                "oauth_device_code_grant_enabled": true,
                "access_token_lifetime": 300,
                "refresh_token_lifetime": null,
                "id_token_lifetime": 1,
                "temporary_token_lifetime": 2592000,
                "backchannel_logout_uri": "https://p.test/logout",
                "backchannel_logout_session_required": true,
                "redirect_uris": [
                    { "value": "https://p.test/cb" },
                    { "value": "https://p.test/cb2", "enabled": false }
                ],
                "post_logout_redirect_uris": [{ "value": "https://p.test/bye", "enabled": true }],
                "web_origins": ["https://p.test"]
            }))
            .expect("accepted"),
            IamOperation::applications_update(
                id,
                ApplicationUpdateInput {
                    consent_required: Some(true),
                    require_pkce: Some(false),
                    direct_access_grants_enabled: Some(true),
                    oauth_device_code_grant_enabled: Some(true),
                    access_token_lifetime: Some(Some(300)),
                    refresh_token_lifetime: Some(None),
                    id_token_lifetime: Some(Some(1)),
                    temporary_token_lifetime: Some(Some(2_592_000)),
                    backchannel_logout_uri: Some(Some("https://p.test/logout")),
                    backchannel_logout_session_required: Some(true),
                    redirect_uris: Some(&[
                        RedirectEntryInput {
                            value: "https://p.test/cb",
                            enabled: true
                        },
                        RedirectEntryInput {
                            value: "https://p.test/cb2",
                            enabled: false
                        },
                    ]),
                    post_logout_redirect_uris: Some(&[RedirectEntryInput {
                        value: "https://p.test/bye",
                        enabled: true
                    }]),
                    web_origins: Some(&["https://p.test"]),
                    ..Default::default()
                }
            )
            .unwrap()
        );
        assert_eq!(
            read_update(json!({ "backchannel_logout_uri": null })).expect("accepted"),
            IamOperation::applications_update(
                id,
                ApplicationUpdateInput {
                    backchannel_logout_uri: Some(None),
                    ..Default::default()
                }
            )
            .unwrap()
        );
    }

    #[test]
    fn spec_iam_application_detail_1_a_bad_update_is_a_400_and_an_unknown_field_is_not_read() {
        let id = Uuid::new_v4();
        let eleven: Vec<Value> = (0..11)
            .map(|i| json!({ "value": format!("https://a{i}.test/cb") }))
            .collect();
        for operation in [
            json!({ "type": "applications.update", "id": id }),
            json!({ "type": "applications.update", "id": id, "access_token_lifetime": 0 }),
            json!({ "type": "applications.update", "id": id, "id_token_lifetime": 2592001 }),
            json!({ "type": "applications.update", "id": id, "refresh_token_lifetime": -5 }),
            json!({ "type": "applications.update", "id": id, "backchannel_logout_uri": "http://p.test/x" }),
            json!({ "type": "applications.update", "id": id, "backchannel_logout_uri": "/relative" }),
            json!({ "type": "applications.update", "id": id, "redirect_uris": eleven }),
            json!({ "type": "applications.update", "id": id, "post_logout_redirect_uris": eleven }),
            json!({ "type": "applications.update", "id": id, "post_logout_redirect_uris": [{ "value": "nope" }] }),
            json!({ "type": "applications.update", "id": id, "web_origins": (0..11).map(|i| format!("https://a{i}.test")).collect::<Vec<_>>() }),
        ] {
            assert_eq!(
                status_of(read(body(operation.clone())).expect_err("refused")),
                StatusCode::BAD_REQUEST,
                "{operation}"
            );
        }
        for operation in [
            json!({ "type": "applications.update", "id": id, "scopes": [] }),
            json!({ "type": "applications.update", "id": id, "access_token_lifetime": "300" }),
            json!({ "type": "applications.update", "id": id, "redirect_uris": ["https://p.test/cb"] }),
            json!({ "type": "applications.update", "id": id, "redirect_uris": [{ "value": "https://p.test/cb", "extra": 1 }] }),
            json!({ "type": "applications.update", "id": id, "redirect_uris": [{ "enabled": true }] }),
        ] {
            assert!(
                serde_json::from_value::<IamRequestBody>(body(operation.clone())).is_err(),
                "{operation}"
            );
        }
    }

    #[test]
    fn spec_iam_application_detail_2_reveal_secret_takes_a_uuid_and_nothing_else() {
        let id = Uuid::new_v4();

        assert_eq!(
            read(body(
                json!({ "type": "applications.reveal_secret", "id": id })
            ))
            .expect("accepted")
            .operation,
            IamOperation::ApplicationsRevealSecret { id }
        );
        for operation in [
            json!({ "type": "applications.reveal_secret" }),
            json!({ "type": "applications.reveal_secret", "id": "not-a-uuid" }),
            json!({ "type": "applications.reveal_secret", "id": id, "force": true }),
        ] {
            assert!(
                serde_json::from_value::<IamRequestBody>(body(operation.clone())).is_err(),
                "{operation}"
            );
        }
    }

    #[test]
    fn spec_iam_roles_1_each_role_body_is_accepted() {
        use autharie_core::iam::operation::RoleUpdateInput;

        let id = Uuid::new_v4();

        assert_eq!(
            read(body(json!({ "type": "roles.list" })))
                .expect("accepted")
                .operation,
            IamOperation::roles_list(None, None, None).unwrap()
        );
        assert_eq!(
            read(body(
                json!({ "type": "roles.list", "page": 2, "limit": 50, "search": " aud " })
            ))
            .expect("accepted")
            .operation,
            IamOperation::roles_list(Some(2), Some(50), Some("aud")).unwrap()
        );
        assert_eq!(
            read(body(json!({ "type": "roles.get", "id": id })))
                .expect("accepted")
                .operation,
            IamOperation::RolesGet { id }
        );
        assert_eq!(
            read(body(json!({ "type": "roles.create", "name": " Auditor " })))
                .expect("accepted")
                .operation,
            IamOperation::roles_create("Auditor", None, None).unwrap()
        );
        assert_eq!(
            read(body(json!({
                "type": "roles.create", "name": "Auditor", "description": "Reads",
                "permissions": ["a:read", "b", "a:read"]
            })))
            .expect("accepted")
            .operation,
            IamOperation::roles_create("Auditor", Some("Reads"), Some(&["a:read", "b"])).unwrap()
        );
        assert_eq!(
            read(body(json!({
                "type": "roles.update", "id": id, "name": "New", "description": null,
                "require_mfa": true, "permissions": []
            })))
            .expect("accepted")
            .operation,
            IamOperation::roles_update(
                id,
                RoleUpdateInput {
                    name: Some("New"),
                    description: Some(None),
                    require_mfa: Some(true),
                    permissions: Some(&[]),
                }
            )
            .unwrap()
        );
        assert_eq!(
            read(body(
                json!({ "type": "roles.update", "id": id, "description": "Reads" })
            ))
            .expect("accepted")
            .operation,
            IamOperation::roles_update(
                id,
                RoleUpdateInput {
                    description: Some(Some("Reads")),
                    ..Default::default()
                }
            )
            .unwrap()
        );
        assert_eq!(
            read(body(json!({ "type": "roles.delete", "id": id })))
                .expect("accepted")
                .operation,
            IamOperation::RolesDelete { id }
        );
    }

    #[test]
    fn spec_iam_roles_1_invalid_role_input_is_a_400() {
        let id = Uuid::new_v4();
        let hundred_and_one: Vec<String> = (0..101).map(|i| format!("p{i}")).collect();
        for operation in [
            json!({ "type": "roles.list", "page": 0 }),
            json!({ "type": "roles.list", "limit": 51 }),
            json!({ "type": "roles.create", "name": "  " }),
            json!({ "type": "roles.create", "name": "a".repeat(101) }),
            json!({ "type": "roles.create", "name": "a\nb" }),
            json!({ "type": "roles.create", "name": "R", "description": "a".repeat(501) }),
            json!({ "type": "roles.create", "name": "R", "permissions": ["bad perm"] }),
            json!({ "type": "roles.create", "name": "R", "permissions": [""] }),
            json!({ "type": "roles.create", "name": "R", "permissions": ["a".repeat(65)] }),
            json!({ "type": "roles.create", "name": "R", "permissions": hundred_and_one }),
            json!({ "type": "roles.update", "id": id }),
            json!({ "type": "roles.update", "id": id, "name": "" }),
            json!({ "type": "roles.update", "id": id, "description": "a".repeat(501) }),
            json!({ "type": "roles.update", "id": id, "permissions": ["a/b"] }),
        ] {
            assert_eq!(
                status_of(read(body(operation.clone())).expect_err("refused")),
                StatusCode::BAD_REQUEST,
                "{operation}"
            );
        }
    }

    #[test]
    fn spec_iam_roles_1_unknown_fields_bad_ids_and_wrong_types_are_not_read() {
        let id = Uuid::new_v4();
        for operation in [
            json!({ "type": "roles.list", "kind": "realm" }),
            json!({ "type": "roles.get" }),
            json!({ "type": "roles.get", "id": "not-a-uuid" }),
            json!({ "type": "roles.get", "id": id, "client_id": "x" }),
            json!({ "type": "roles.create" }),
            json!({ "type": "roles.create", "name": "R", "require_mfa": true }),
            json!({ "type": "roles.create", "name": "R", "permissions": "a" }),
            json!({ "type": "roles.update", "id": "not-a-uuid", "name": "R" }),
            json!({ "type": "roles.update", "id": id, "name": "R", "default": true }),
            json!({ "type": "roles.update", "id": id, "require_mfa": "yes" }),
            json!({ "type": "roles.delete" }),
            json!({ "type": "roles.delete", "id": "not-a-uuid" }),
            json!({ "type": "roles.delete", "id": id, "force": true }),
        ] {
            assert!(
                serde_json::from_value::<IamRequestBody>(body(operation.clone())).is_err(),
                "{operation}"
            );
        }
    }

    #[test]
    fn spec_iam_organisations_1_each_organisation_body_is_accepted() {
        let id = Uuid::new_v4();

        assert_eq!(
            read(body(json!({ "type": "organisations.list" })))
                .expect("accepted")
                .operation,
            IamOperation::organisations_list(None, None, None).unwrap()
        );
        assert_eq!(
            read(body(
                json!({ "type": "organisations.list", "page": 2, "limit": 50, "search": " ac " })
            ))
            .expect("accepted")
            .operation,
            IamOperation::organisations_list(Some(2), Some(50), Some("ac")).unwrap()
        );
        assert_eq!(
            read(body(json!({ "type": "organisations.get", "id": id })))
                .expect("accepted")
                .operation,
            IamOperation::OrganisationsGet { id }
        );
        assert_eq!(
            read(body(
                json!({ "type": "organisations.create", "name": " Acme ", "alias": "acme" })
            ))
            .expect("accepted")
            .operation,
            IamOperation::organisations_create("Acme", "acme", None, None, None, None).unwrap()
        );
        assert_eq!(
            read(body(json!({
                "type": "organisations.create", "name": "Acme", "alias": "acme",
                "description": "Customer", "domain": "ACME.com", "enabled": false,
                "redirect_url": "https://acme.com/cb"
            })))
            .expect("accepted")
            .operation,
            IamOperation::organisations_create(
                "Acme",
                "acme",
                Some("Customer"),
                Some("acme.com"),
                Some(false),
                Some("https://acme.com/cb")
            )
            .unwrap()
        );
        assert_eq!(
            read(body(json!({
                "type": "organisations.update", "id": id, "name": "New", "alias": "new",
                "description": null, "domain": null, "enabled": true, "redirect_url": null
            })))
            .expect("accepted")
            .operation,
            IamOperation::organisations_update(
                id,
                OrganisationUpdateInput {
                    name: Some("New"),
                    alias: Some("new"),
                    description: Some(None),
                    domain: Some(None),
                    enabled: Some(true),
                    redirect_url: Some(None),
                }
            )
            .unwrap()
        );
        assert_eq!(
            read(body(
                json!({ "type": "organisations.update", "id": id, "domain": "acme.com" })
            ))
            .expect("accepted")
            .operation,
            IamOperation::organisations_update(
                id,
                OrganisationUpdateInput {
                    domain: Some(Some("acme.com")),
                    ..Default::default()
                }
            )
            .unwrap()
        );
        assert_eq!(
            read(body(json!({ "type": "organisations.delete", "id": id })))
                .expect("accepted")
                .operation,
            IamOperation::OrganisationsDelete { id }
        );
    }

    #[test]
    fn spec_iam_organisations_1_invalid_organisation_input_is_a_400() {
        let id = Uuid::new_v4();
        for operation in [
            json!({ "type": "organisations.list", "page": 0 }),
            json!({ "type": "organisations.list", "limit": 51 }),
            json!({ "type": "organisations.create", "name": "  ", "alias": "a" }),
            json!({ "type": "organisations.create", "name": "a".repeat(101), "alias": "a" }),
            json!({ "type": "organisations.create", "name": "a\nb", "alias": "a" }),
            json!({ "type": "organisations.create", "name": "A", "alias": "" }),
            json!({ "type": "organisations.create", "name": "A", "alias": "Bad" }),
            json!({ "type": "organisations.create", "name": "A", "alias": "-a" }),
            json!({ "type": "organisations.create", "name": "A", "alias": "a".repeat(64) }),
            json!({ "type": "organisations.create", "name": "A", "alias": "a", "description": "a".repeat(501) }),
            json!({ "type": "organisations.create", "name": "A", "alias": "a", "domain": "bad domain" }),
            json!({ "type": "organisations.create", "name": "A", "alias": "a", "domain": "https://a.com" }),
            json!({ "type": "organisations.create", "name": "A", "alias": "a", "domain": "" }),
            json!({ "type": "organisations.create", "name": "A", "alias": "a", "redirect_url": "http://acme.com" }),
            json!({ "type": "organisations.create", "name": "A", "alias": "a", "redirect_url": "https://acme.com/#x" }),
            json!({ "type": "organisations.create", "name": "A", "alias": "a", "redirect_url": "acme.com" }),
            json!({ "type": "organisations.update", "id": id }),
            json!({ "type": "organisations.update", "id": id, "name": "" }),
            json!({ "type": "organisations.update", "id": id, "alias": "Bad" }),
            json!({ "type": "organisations.update", "id": id, "domain": "a b" }),
            json!({ "type": "organisations.update", "id": id, "redirect_url": "ftp://a.com" }),
            json!({ "type": "organisations.update", "id": id, "description": "a".repeat(501) }),
        ] {
            assert_eq!(
                status_of(read(body(operation.clone())).expect_err("refused")),
                StatusCode::BAD_REQUEST,
                "{operation}"
            );
        }
    }

    #[test]
    fn spec_iam_organisations_1_unknown_fields_bad_ids_and_wrong_types_are_not_read() {
        let id = Uuid::new_v4();
        for operation in [
            json!({ "type": "organisations.list", "kind": "x" }),
            json!({ "type": "organisations.get" }),
            json!({ "type": "organisations.get", "id": "not-a-uuid" }),
            json!({ "type": "organisations.get", "id": id, "members": true }),
            json!({ "type": "organisations.create", "name": "A" }),
            json!({ "type": "organisations.create", "alias": "a" }),
            json!({ "type": "organisations.create", "name": "A", "alias": "a", "attributes": {} }),
            json!({ "type": "organisations.create", "name": "A", "alias": "a", "enabled": "yes" }),
            json!({ "type": "organisations.update", "id": "not-a-uuid", "name": "A" }),
            json!({ "type": "organisations.update", "id": id, "name": "A", "sso": true }),
            json!({ "type": "organisations.update", "id": id, "enabled": null, "name": 3 }),
            json!({ "type": "organisations.delete" }),
            json!({ "type": "organisations.delete", "id": "not-a-uuid" }),
            json!({ "type": "organisations.delete", "id": id, "force": true }),
        ] {
            assert!(
                serde_json::from_value::<IamRequestBody>(body(operation.clone())).is_err(),
                "{operation}"
            );
        }
    }

    #[test]
    fn spec_iam_email_templates_1_each_body_is_accepted() {
        let id = Uuid::new_v4();
        let structure = json!({ "children": [] });

        assert_eq!(
            read(body(json!({ "type": "email_templates.list" })))
                .expect("accepted")
                .operation,
            IamOperation::email_templates_list(None, None, None, None).unwrap()
        );
        assert_eq!(
            read(body(json!({
                "type": "email_templates.list", "page": 2, "limit": 50, "search": " wel ",
                "email_type": "magic_link"
            })))
            .expect("accepted")
            .operation,
            IamOperation::email_templates_list(Some(2), Some(50), Some("wel"), Some("magic_link"))
                .unwrap()
        );
        assert_eq!(
            read(body(json!({ "type": "email_templates.get", "id": id })))
                .expect("accepted")
                .operation,
            IamOperation::EmailTemplatesGet { id }
        );
        assert_eq!(
            read(body(
                json!({ "type": "email_templates.variables", "email_type": "reset_password" })
            ))
            .expect("accepted")
            .operation,
            IamOperation::email_templates_variables("reset_password").unwrap()
        );
        assert_eq!(
            read(body(
                json!({ "type": "email_templates.export", "id": id, "format": "json" })
            ))
            .expect("accepted")
            .operation,
            IamOperation::email_templates_export(id, "json").unwrap()
        );
        assert_eq!(
            read(body(json!({
                "type": "email_templates.create", "name": " Welcome ",
                "email_type": "magic_link", "mjml": "<mjml/>"
            })))
            .expect("accepted")
            .operation,
            IamOperation::email_templates_create("Welcome", "magic_link", Some("<mjml/>"), None)
                .unwrap()
        );
        assert_eq!(
            read(body(json!({
                "type": "email_templates.create", "name": "Welcome",
                "email_type": "email_verification", "structure": structure
            })))
            .expect("accepted")
            .operation,
            IamOperation::email_templates_create(
                "Welcome",
                "email_verification",
                None,
                Some(&structure)
            )
            .unwrap()
        );
        assert_eq!(
            read(body(
                json!({ "type": "email_templates.rename", "id": id, "name": " New " })
            ))
            .expect("accepted")
            .operation,
            IamOperation::email_templates_rename(id, "New").unwrap()
        );
        let layout = json!({ "children": [{ "type": "text" }] });
        assert_eq!(
            read(body(json!({
                "type": "email_templates.update", "id": id, "name": " New ",
                "structure": layout
            })))
            .expect("accepted")
            .operation,
            IamOperation::email_templates_update(id, Some("New"), &layout).unwrap()
        );
        for without in [
            json!({ "type": "email_templates.update", "id": id, "structure": layout }),
            json!({
                "type": "email_templates.update", "id": id, "name": null,
                "structure": layout
            }),
        ] {
            assert_eq!(
                read(body(without)).expect("accepted").operation,
                IamOperation::email_templates_update(id, None, &layout).unwrap()
            );
        }
        assert_eq!(
            read(body(json!({ "type": "email_templates.delete", "id": id })))
                .expect("accepted")
                .operation,
            IamOperation::EmailTemplatesDelete { id }
        );
    }

    #[test]
    fn spec_iam_email_templates_1_invalid_input_is_a_400() {
        let id = Uuid::new_v4();
        let create = |extra: Value| {
            let mut operation = json!({
                "type": "email_templates.create", "name": "N", "email_type": "magic_link"
            });
            operation
                .as_object_mut()
                .expect("an object")
                .extend(extra.as_object().expect("an object").clone());
            operation
        };
        for operation in [
            json!({ "type": "email_templates.list", "page": 0 }),
            json!({ "type": "email_templates.list", "limit": 51 }),
            json!({ "type": "email_templates.list", "email_type": "welcome" }),
            json!({ "type": "email_templates.variables", "email_type": "welcome" }),
            json!({ "type": "email_templates.export", "id": id, "format": "html" }),
            json!({ "type": "email_templates.rename", "id": id, "name": " " }),
            json!({ "type": "email_templates.rename", "id": id, "name": "a".repeat(101) }),
            json!({ "type": "email_templates.update", "id": id, "structure": [] }),
            json!({ "type": "email_templates.update", "id": id, "structure": "text" }),
            json!({ "type": "email_templates.update", "id": id, "structure": null }),
            json!({
                "type": "email_templates.update", "id": id,
                "structure": { "k": "a".repeat(262_145) }
            }),
            json!({
                "type": "email_templates.update", "id": id, "name": " ", "structure": {}
            }),
            json!({
                "type": "email_templates.update", "id": id, "name": "a".repeat(101),
                "structure": {}
            }),
            json!({
                "type": "email_templates.create", "name": " ", "email_type": "magic_link",
                "mjml": "<mjml/>"
            }),
            json!({
                "type": "email_templates.create", "name": "a\nb", "email_type": "magic_link",
                "mjml": "<mjml/>"
            }),
            json!({
                "type": "email_templates.create", "name": "a".repeat(101),
                "email_type": "magic_link", "mjml": "<mjml/>"
            }),
            json!({
                "type": "email_templates.create", "name": "N", "email_type": "welcome",
                "mjml": "<mjml/>"
            }),
            create(json!({})),
            create(json!({ "mjml": "<mjml/>", "structure": {} })),
            create(json!({ "mjml": "a".repeat(262_145) })),
            create(json!({ "structure": [] })),
            create(json!({ "structure": { "k": "a".repeat(262_145) } })),
        ] {
            assert_eq!(
                status_of(read(body(operation.clone())).expect_err("refused")),
                StatusCode::BAD_REQUEST,
                "{}",
                operation.to_string().chars().take(200).collect::<String>()
            );
        }
    }

    #[test]
    fn spec_iam_email_templates_1_unknown_fields_bad_ids_and_wrong_types_are_not_read() {
        let id = Uuid::new_v4();
        for operation in [
            json!({ "type": "email_templates.list", "order": "asc" }),
            json!({ "type": "email_templates.get" }),
            json!({ "type": "email_templates.get", "id": "not-a-uuid" }),
            json!({ "type": "email_templates.get", "id": id, "realm": "x" }),
            json!({ "type": "email_templates.variables" }),
            json!({ "type": "email_templates.export", "id": "not-a-uuid", "format": "json" }),
            json!({ "type": "email_templates.export", "id": id }),
            json!({ "type": "email_templates.create", "name": "N" }),
            json!({
                "type": "email_templates.create", "name": "N", "email_type": "magic_link",
                "mjml": "<mjml/>", "tree": []
            }),
            json!({
                "type": "email_templates.create", "name": "N", "email_type": "magic_link",
                "mjml": 1
            }),
            json!({ "type": "email_templates.rename", "id": "not-a-uuid", "name": "N" }),
            json!({ "type": "email_templates.rename", "id": id }),
            json!({ "type": "email_templates.update", "id": id }),
            json!({ "type": "email_templates.update", "id": id, "name": "N" }),
            json!({ "type": "email_templates.update", "id": "not-a-uuid", "structure": {} }),
            json!({
                "type": "email_templates.update", "id": id, "structure": {}, "mjml": "<mjml/>"
            }),
            json!({ "type": "email_templates.delete" }),
            json!({ "type": "email_templates.delete", "id": "not-a-uuid" }),
            json!({ "type": "email_templates.delete", "id": id, "force": true }),
        ] {
            assert!(
                serde_json::from_value::<IamRequestBody>(body(operation.clone())).is_err(),
                "{operation}"
            );
        }
    }

    #[test]
    fn spec_iam_portal_pages_1_each_body_is_accepted() {
        let tree = json!([{ "type": "box", "children": [] }]);
        let theme_id = Uuid::new_v4();

        assert_eq!(
            read(body(json!({
                "type": "portal_pages.get", "theme_id": theme_id,
                "page_type": "magic_link_request"
            })))
            .expect("accepted")
            .operation,
            IamOperation::portal_pages_get(theme_id, "magic_link_request").unwrap()
        );
        assert_eq!(
            read(body(json!({
                "type": "portal_pages.put", "theme_id": theme_id,
                "page_type": "login", "tree": tree
            })))
            .expect("accepted")
            .operation,
            IamOperation::portal_pages_put(theme_id, "login", &tree).unwrap()
        );
        assert!(
            read(body(json!({
                "type": "portal_pages.put", "theme_id": theme_id,
                "page_type": "login", "tree": []
            })))
            .is_ok()
        );
    }

    #[test]
    fn spec_iam_portal_pages_1_an_unknown_page_a_bad_tree_or_an_oversized_one_is_a_400() {
        let theme_id = Uuid::new_v4();
        for operation in [
            json!({ "type": "portal_pages.get", "theme_id": theme_id, "page_type": "nope" }),
            json!({
                "type": "portal_pages.get", "theme_id": theme_id, "page_type": "forgotPassword"
            }),
            json!({
                "type": "portal_pages.put", "theme_id": theme_id, "page_type": "nope",
                "tree": []
            }),
            json!({
                "type": "portal_pages.put", "theme_id": theme_id, "page_type": "login",
                "tree": {}
            }),
            json!({
                "type": "portal_pages.put", "theme_id": theme_id, "page_type": "login",
                "tree": "[]"
            }),
            json!({
                "type": "portal_pages.put", "theme_id": theme_id, "page_type": "login",
                "tree": null
            }),
            json!({
                "type": "portal_pages.put", "theme_id": theme_id, "page_type": "login",
                "tree": ["a".repeat(131_072)]
            }),
        ] {
            assert_eq!(
                status_of(read(body(operation.clone())).expect_err("refused")),
                StatusCode::BAD_REQUEST,
                "{}",
                operation.to_string().chars().take(200).collect::<String>()
            );
        }
    }

    #[test]
    fn spec_themes_14_a_page_operation_without_a_theme_is_refused_before_the_data_plane() {
        let theme_id = Uuid::new_v4();
        for operation in [
            json!({ "type": "portal_pages.get", "page_type": "login" }),
            json!({ "type": "portal_pages.put", "page_type": "login", "tree": [] }),
            json!({
                "type": "portal_pages.get", "theme_id": "not-a-uuid", "page_type": "login"
            }),
            json!({ "type": "portal_pages.get", "theme_id": null, "page_type": "login" }),
            json!({ "type": "portal_pages.list" }),
            json!({ "type": "portal_pages.list", "theme_id": theme_id }),
            json!({ "type": "portal_pages.get", "theme_id": theme_id }),
            json!({ "type": "portal_pages.put", "theme_id": theme_id, "page_type": "login" }),
            json!({ "type": "portal_pages.put", "theme_id": theme_id, "tree": [] }),
            json!({
                "type": "portal_pages.get", "theme_id": theme_id, "page_type": "login",
                "realm": "x"
            }),
        ] {
            assert!(
                serde_json::from_value::<IamRequestBody>(body(operation.clone())).is_err(),
                "{operation}"
            );
        }
    }

    #[test]
    fn spec_themes_1_each_theme_body_is_accepted() {
        let id = Uuid::new_v4();
        let tokens = json!({ "colors": { "primaryButton": "#222222" } });
        let tree = json!([{ "type": "box" }]);

        for (operation, expected) in [
            (
                json!({ "type": "portal_themes.list" }),
                IamOperation::PortalThemesList,
            ),
            (
                json!({ "type": "portal_themes.get", "theme_id": id }),
                IamOperation::PortalThemesGet { theme_id: id },
            ),
            (
                json!({ "type": "portal_themes.create", "name": " Noel " }),
                IamOperation::portal_themes_create("Noel", None, None).unwrap(),
            ),
            (
                json!({
                    "type": "portal_themes.create", "name": "Paques", "tokens": tokens,
                    "copy_of": id
                }),
                IamOperation::portal_themes_create("Paques", Some(&tokens), Some(id)).unwrap(),
            ),
            (
                json!({
                    "type": "portal_themes.update", "theme_id": id, "name": "Noel",
                    "tokens": tokens, "remove_dark_palette": false
                }),
                IamOperation::portal_themes_update(id, Some("Noel"), Some(&tokens), Some(false))
                    .unwrap(),
            ),
            (
                json!({
                    "type": "portal_themes.update", "theme_id": id,
                    "remove_dark_palette": true
                }),
                IamOperation::portal_themes_update(id, None, None, Some(true)).unwrap(),
            ),
            (
                json!({ "type": "portal_themes.delete", "theme_id": id }),
                IamOperation::PortalThemesDelete { theme_id: id },
            ),
            (
                json!({ "type": "portal_themes.activate", "theme_id": id }),
                IamOperation::portal_themes_activate(id, &[]).unwrap(),
            ),
            (
                json!({
                    "type": "portal_themes.activate", "theme_id": id,
                    "fill": { "login": tree, "register": [] }
                }),
                IamOperation::portal_themes_activate(
                    id,
                    &[("login", &tree), ("register", &json!([]))],
                )
                .unwrap(),
            ),
            (
                json!({ "type": "portal_themes.deactivate" }),
                IamOperation::PortalThemesDeactivate,
            ),
        ] {
            assert_eq!(
                read(body(operation.clone())).expect("accepted").operation,
                expected,
                "{operation}"
            );
        }
    }

    #[test]
    fn spec_themes_4_a_refused_theme_body_is_a_400() {
        let id = Uuid::new_v4();
        for operation in [
            json!({ "type": "portal_themes.create", "name": "" }),
            json!({ "type": "portal_themes.create", "name": "a".repeat(81) }),
            json!({
                "type": "portal_themes.create", "name": "N",
                "tokens": { "colors": { "primaryButton": "red" } }
            }),
            json!({ "type": "portal_themes.create", "name": "N", "tokens": [] }),
            json!({ "type": "portal_themes.update", "theme_id": id }),
            json!({ "type": "portal_themes.update", "theme_id": id, "name": " " }),
            json!({
                "type": "portal_themes.update", "theme_id": id,
                "tokens": { "darkColors": { "links": "#000000" } },
                "remove_dark_palette": true
            }),
            json!({
                "type": "portal_themes.update", "theme_id": id,
                "tokens": { "unknown": {} }
            }),
            json!({
                "type": "portal_themes.activate", "theme_id": id,
                "fill": { "nope": [] }
            }),
            json!({
                "type": "portal_themes.activate", "theme_id": id,
                "fill": { "login": {} }
            }),
            json!({
                "type": "portal_themes.activate", "theme_id": id,
                "fill": { "login": ["a".repeat(131_072)] }
            }),
        ] {
            assert_eq!(
                status_of(read(body(operation.clone())).expect_err("refused")),
                StatusCode::BAD_REQUEST,
                "{}",
                operation.to_string().chars().take(200).collect::<String>()
            );
        }
    }

    #[test]
    fn spec_themes_1_unknown_fields_and_bad_ids_in_a_theme_body_are_not_read() {
        let id = Uuid::new_v4();
        for operation in [
            json!({ "type": "portal_themes.list", "page": 1 }),
            json!({ "type": "portal_themes.get" }),
            json!({ "type": "portal_themes.get", "theme_id": null }),
            json!({ "type": "portal_themes.get", "theme_id": "nope" }),
            json!({ "type": "portal_themes.get", "theme_id": id, "page_type": "login" }),
            json!({ "type": "portal_themes.create" }),
            json!({ "type": "portal_themes.create", "name": "N", "copy_of": "nope" }),
            json!({ "type": "portal_themes.create", "name": "N", "layout_id": id }),
            json!({ "type": "portal_themes.update", "name": "N" }),
            json!({ "type": "portal_themes.update", "theme_id": "nope", "name": "N" }),
            json!({ "type": "portal_themes.delete" }),
            json!({ "type": "portal_themes.delete", "theme_id": id, "force": true }),
            json!({ "type": "portal_themes.activate" }),
            json!({ "type": "portal_themes.activate", "theme_id": id, "fill": [] }),
            json!({ "type": "portal_themes.deactivate", "theme_id": id }),
        ] {
            assert!(
                serde_json::from_value::<IamRequestBody>(body(operation.clone())).is_err(),
                "{operation}"
            );
        }
    }
}
