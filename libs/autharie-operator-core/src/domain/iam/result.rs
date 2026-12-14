use std::fmt;

use serde::Serialize;
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApplicationSummary {
    pub id: String,
    pub client_id: String,
    pub name: String,
    pub enabled: bool,
    pub client_type: String,
    pub public_client: bool,
    pub service_account_enabled: bool,
    pub protocol: String,
    pub registration_source: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RedirectUriEntry {
    pub id: String,
    pub value: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WebOriginEntry {
    pub id: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApplicationDetail {
    #[serde(flatten)]
    pub summary: ApplicationSummary,
    pub direct_access_grants_enabled: bool,
    pub require_pkce: bool,
    pub token_exchange_enabled: bool,
    pub consent_required: bool,
    pub oauth_device_code_grant_enabled: bool,
    pub redirect_uris: Vec<RedirectUriEntry>,
    pub post_logout_redirect_uris: Vec<RedirectUriEntry>,
    pub web_origins: Vec<WebOriginEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_token_lifetime: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token_lifetime: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id_token_lifetime: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temporary_token_lifetime: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backchannel_logout_uri: Option<String>,
    pub backchannel_logout_session_required: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApplicationPage {
    pub items: Vec<ApplicationSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page: Option<u32>,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct AdminAccess {
    pub client_id: String,
    pub client_secret: String,
}

impl fmt::Debug for AdminAccess {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AdminAccess")
            .field("client_id", &self.client_id)
            .field("client_secret", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct AdminUser {
    pub username: String,
    pub password: String,
}

impl fmt::Debug for AdminUser {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AdminUser")
            .field("username", &"<redacted>")
            .field("password", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct RealmCreated {
    pub name: String,
    pub id: String,
}

impl fmt::Debug for RealmCreated {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RealmCreated")
            .field("name", &"<redacted>")
            .field("id", &self.id)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct UserSummary {
    pub id: String,
    pub username: String,
    pub email: String,
    pub firstname: String,
    pub lastname: String,
    pub enabled: bool,
    pub email_verified: bool,
    pub created_at: String,
}

impl fmt::Debug for UserSummary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UserSummary")
            .field("id", &self.id)
            .field("username", &"<redacted>")
            .field("email", &"<redacted>")
            .field("firstname", &"<redacted>")
            .field("lastname", &"<redacted>")
            .field("enabled", &self.enabled)
            .field("email_verified", &self.email_verified)
            .field("created_at", &self.created_at)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct UserSession {
    pub id: String,
    pub ip_address: String,
    pub user_agent: String,
    pub created_at: String,
    pub last_seen_at: String,
}

impl fmt::Debug for UserSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UserSession")
            .field("id", &self.id)
            .field("ip_address", &"<redacted>")
            .field("user_agent", &"<redacted>")
            .field("created_at", &self.created_at)
            .field("last_seen_at", &self.last_seen_at)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UserDetail {
    #[serde(flatten)]
    pub summary: UserSummary,
    pub required_actions: Vec<String>,
    pub sessions: Vec<UserSession>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UserPage {
    pub items: Vec<UserSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page: Option<u32>,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct UserCreated {
    pub id: String,
    pub username: String,
    pub temporary_password: String,
}

impl fmt::Debug for UserCreated {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UserCreated")
            .field("id", &self.id)
            .field("username", &"<redacted>")
            .field("temporary_password", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct PasswordReset {
    pub id: String,
    pub temporary_password: String,
}

impl fmt::Debug for PasswordReset {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PasswordReset")
            .field("id", &self.id)
            .field("temporary_password", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UserRef {
    pub id: String,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct ApplicationCreated {
    pub id: String,
    pub client_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
}

impl fmt::Debug for ApplicationCreated {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ApplicationCreated")
            .field("id", &self.id)
            .field("client_id", &"<redacted>")
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApplicationRef {
    pub id: String,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct SecretRevealed {
    pub client_secret: String,
}

impl fmt::Debug for SecretRevealed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SecretRevealed")
            .field("client_secret", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionsRevoked {
    pub id: String,
    pub revoked: u32,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct RoleSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    pub permissions: Vec<String>,
    pub require_mfa: bool,
    pub created_at: String,
}

impl fmt::Debug for RoleSummary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RoleSummary")
            .field("id", &self.id)
            .field("name", &"<redacted>")
            .field("description", &"<redacted>")
            .field("permissions", &"<redacted>")
            .field("require_mfa", &self.require_mfa)
            .field("created_at", &self.created_at)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoleDetail {
    #[serde(flatten)]
    pub summary: RoleSummary,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RolePage {
    pub items: Vec<RoleSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoleRef {
    pub id: String,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct OrganisationSummary {
    pub id: String,
    pub name: String,
    pub alias: String,
    pub description: String,
    pub domain: String,
    pub enabled: bool,
    pub redirect_url: String,
    pub created_at: String,
}

impl fmt::Debug for OrganisationSummary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OrganisationSummary")
            .field("id", &self.id)
            .field("name", &"<redacted>")
            .field("alias", &"<redacted>")
            .field("description", &"<redacted>")
            .field("domain", &"<redacted>")
            .field("enabled", &self.enabled)
            .field("redirect_url", &"<redacted>")
            .field("created_at", &self.created_at)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OrganisationDetail {
    #[serde(flatten)]
    pub summary: OrganisationSummary,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OrganisationPage {
    pub items: Vec<OrganisationSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OrganisationRef {
    pub id: String,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct TemplateSummary {
    pub id: String,
    pub name: String,
    pub email_type: String,
    pub created_at: String,
    pub updated_at: String,
}

impl fmt::Debug for TemplateSummary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TemplateSummary")
            .field("id", &self.id)
            .field("name", &"<redacted>")
            .field("email_type", &self.email_type)
            .field("created_at", &self.created_at)
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct TemplateDetail {
    #[serde(flatten)]
    pub summary: TemplateSummary,
    pub mjml: String,
    pub structure: Value,
}

impl fmt::Debug for TemplateDetail {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TemplateDetail")
            .field("summary", &self.summary)
            .field("mjml", &"<redacted>")
            .field("structure", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TemplatePage {
    pub items: Vec<TemplateSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Variables {
    pub variables: Vec<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Exported {
    pub format: String,
    pub content: String,
}

impl fmt::Debug for Exported {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Exported")
            .field("format", &self.format)
            .field("content", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TemplateRef {
    pub id: String,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct ThemeEntry {
    pub id: String,
    pub name: String,
    pub tokens: Value,
    pub live: bool,
    pub customised_pages: Vec<String>,
}

impl fmt::Debug for ThemeEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ThemeEntry")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("tokens", &"<redacted>")
            .field("live", &self.live)
            .field("customised_pages", &self.customised_pages)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ThemeList {
    pub active_theme_id: Option<String>,
    pub items: Vec<ThemeEntry>,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct ThemePack {
    pub id: String,
    pub name: String,
    pub tokens: Value,
    pub live: bool,
    pub customised_pages: Vec<String>,
    pub pages: Map<String, Value>,
    pub omitted_pages: Vec<String>,
}

impl fmt::Debug for ThemePack {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ThemePack")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("tokens", &"<redacted>")
            .field("live", &self.live)
            .field("customised_pages", &self.customised_pages)
            .field("pages", &"<redacted>")
            .field("omitted_pages", &self.omitted_pages)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ThemeRef {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Done {}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct PageDetail {
    pub page_type: String,
    pub tree: Value,
}

impl fmt::Debug for PageDetail {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PageDetail")
            .field("page_type", &self.page_type)
            .field("tree", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PageRef {
    pub page_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum IamResult {
    Applications(ApplicationPage),
    Application(Box<ApplicationDetail>),
    AdminAccess(AdminAccess),
    AdminUser(AdminUser),
    Realm(RealmCreated),
    Users(UserPage),
    User(Box<UserDetail>),
    UserCreated(UserCreated),
    PasswordReset(PasswordReset),
    UserRef(UserRef),
    SessionsRevoked(SessionsRevoked),
    ApplicationCreated(ApplicationCreated),
    ApplicationRef(ApplicationRef),
    SecretRevealed(SecretRevealed),
    Roles(RolePage),
    Role(Box<RoleDetail>),
    RoleRef(RoleRef),
    Organisations(OrganisationPage),
    Organisation(Box<OrganisationDetail>),
    OrganisationRef(OrganisationRef),
    Templates(TemplatePage),
    Template(Box<TemplateDetail>),
    Variables(Variables),
    Exported(Exported),
    TemplateRef(TemplateRef),
    Page(Box<PageDetail>),
    PageRef(PageRef),
    Themes(ThemeList),
    ThemePack(Box<ThemePack>),
    ThemeRef(ThemeRef),
    Done(Done),
}

impl IamResult {
    pub fn to_json(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;

    pub fn summary(id: &str) -> ApplicationSummary {
        ApplicationSummary {
            id: id.to_string(),
            client_id: format!("app-{id}"),
            name: format!("App {id}"),
            enabled: true,
            client_type: "confidential".to_string(),
            public_client: false,
            service_account_enabled: true,
            protocol: "openid-connect".to_string(),
            registration_source: "admin".to_string(),
            created_at: "2026-10-23T10:00:00Z".to_string(),
        }
    }

    pub fn detail(id: &str) -> ApplicationDetail {
        ApplicationDetail {
            summary: summary(id),
            direct_access_grants_enabled: false,
            require_pkce: true,
            token_exchange_enabled: false,
            consent_required: false,
            oauth_device_code_grant_enabled: false,
            redirect_uris: vec![RedirectUriEntry {
                id: "r1".to_string(),
                value: "https://app.example.com/callback".to_string(),
                enabled: true,
            }],
            post_logout_redirect_uris: vec![RedirectUriEntry {
                id: "p1".to_string(),
                value: "https://app.example.com/bye".to_string(),
                enabled: false,
            }],
            web_origins: vec![WebOriginEntry {
                id: "w1".to_string(),
                value: "https://app.example.com".to_string(),
            }],
            access_token_lifetime: Some(300),
            refresh_token_lifetime: None,
            id_token_lifetime: None,
            temporary_token_lifetime: None,
            backchannel_logout_uri: None,
            backchannel_logout_session_required: false,
            updated_at: "2026-10-24T10:00:00Z".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::fixtures::*;
    use super::*;

    fn keys(value: &Value) -> Vec<&str> {
        let mut keys: Vec<&str> = value
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        keys
    }

    #[test]
    fn spec_realms_create_r8_a_created_realm_is_sealed_as_name_and_id() {
        let result = IamResult::Realm(RealmCreated {
            name: "partners".to_string(),
            id: "r-1".to_string(),
        });

        assert_eq!(
            serde_json::from_slice::<Value>(&result.to_json().unwrap()).unwrap(),
            json!({ "name": "partners", "id": "r-1" })
        );
        assert!(!format!("{result:?}").contains("partners"));
    }

    #[test]
    fn a_summary_carries_exactly_the_frozen_fields() {
        let value = serde_json::to_value(summary("1")).unwrap();

        assert_eq!(
            keys(&value),
            [
                "client_id",
                "client_type",
                "created_at",
                "enabled",
                "id",
                "name",
                "protocol",
                "public_client",
                "registration_source",
                "service_account_enabled",
            ]
        );
    }

    #[test]
    fn a_detail_is_a_summary_and_the_frozen_extras_without_unset_lifetimes() {
        let value = serde_json::to_value(detail("1")).unwrap();

        assert_eq!(
            keys(&value),
            [
                "access_token_lifetime",
                "backchannel_logout_session_required",
                "client_id",
                "client_type",
                "consent_required",
                "created_at",
                "direct_access_grants_enabled",
                "enabled",
                "id",
                "name",
                "oauth_device_code_grant_enabled",
                "post_logout_redirect_uris",
                "protocol",
                "public_client",
                "redirect_uris",
                "registration_source",
                "require_pkce",
                "service_account_enabled",
                "token_exchange_enabled",
                "updated_at",
                "web_origins",
            ]
        );
        assert_eq!(
            value["redirect_uris"],
            json!([{ "id": "r1", "value": "https://app.example.com/callback", "enabled": true }])
        );
        assert_eq!(
            value["post_logout_redirect_uris"],
            json!([{ "id": "p1", "value": "https://app.example.com/bye", "enabled": false }])
        );
        assert_eq!(
            value["web_origins"],
            json!([{ "id": "w1", "value": "https://app.example.com" }])
        );
    }

    #[test]
    fn spec_iam_application_detail_4_set_lifetimes_and_logout_uri_are_present_when_set() {
        let mut full = detail("1");
        full.temporary_token_lifetime = Some(120);
        full.backchannel_logout_uri = Some("https://app.example.com/logout".to_string());
        full.backchannel_logout_session_required = true;

        let value = serde_json::to_value(full).unwrap();

        assert_eq!(value["temporary_token_lifetime"], json!(120));
        assert_eq!(
            value["backchannel_logout_uri"],
            json!("https://app.example.com/logout")
        );
        assert_eq!(value["backchannel_logout_session_required"], json!(true));
        assert_eq!(value["oauth_device_code_grant_enabled"], json!(false));
    }

    #[test]
    fn spec_iam_application_detail_9_a_revealed_secret_is_sealed_and_never_printed() {
        let result = IamResult::SecretRevealed(SecretRevealed {
            client_secret: "client-secret-do-not-print".to_string(),
        });

        assert_eq!(
            sealed(&result),
            json!({ "client_secret": "client-secret-do-not-print" })
        );
        let shown = format!("{result:?} {:#?}", result.clone());
        assert!(!shown.contains("client-secret-do-not-print"), "{shown}");
        assert!(shown.contains("SecretRevealed"));
    }

    #[test]
    fn a_page_names_the_next_page_only_when_there_is_one() {
        let last = IamResult::Applications(ApplicationPage {
            items: vec![summary("1")],
            next_page: None,
        });
        let more = IamResult::Applications(ApplicationPage {
            items: vec![summary("1")],
            next_page: Some(2),
        });

        let last = serde_json::from_slice::<Value>(&last.to_json().unwrap()).unwrap();
        let more = serde_json::from_slice::<Value>(&more.to_json().unwrap()).unwrap();

        assert!(last.get("next_page").is_none());
        assert_eq!(more["next_page"], json!(2));
        assert_eq!(more["items"][0]["id"], json!("1"));
    }

    #[test]
    fn admin_access_serialises_to_the_client_id_and_its_secret_alone() {
        let result = IamResult::AdminAccess(AdminAccess {
            client_id: "autharie-admin".to_string(),
            client_secret: "s3cr3t".to_string(),
        });

        let value = serde_json::from_slice::<Value>(&result.to_json().unwrap()).unwrap();

        assert_eq!(
            value,
            json!({ "client_id": "autharie-admin", "client_secret": "s3cr3t" })
        );
    }

    #[test]
    fn an_admin_user_serialises_to_its_username_and_password_and_never_prints_them() {
        let result = IamResult::AdminUser(AdminUser {
            username: "alice@acme.test".to_string(),
            password: "temp-do-not-print".to_string(),
        });

        let value = serde_json::from_slice::<Value>(&result.to_json().unwrap()).unwrap();
        assert_eq!(
            value,
            json!({ "username": "alice@acme.test", "password": "temp-do-not-print" })
        );
        let shown = format!("{result:?}");
        assert!(!shown.contains("temp-do-not-print"));
        assert!(!shown.contains("alice"));
    }

    fn user_summary() -> UserSummary {
        UserSummary {
            id: "u1".to_string(),
            username: "alice@acme.test".to_string(),
            email: "alice@acme.test".to_string(),
            firstname: "Alice".to_string(),
            lastname: "Martin".to_string(),
            enabled: true,
            email_verified: false,
            created_at: "2026-10-23T10:00:00Z".to_string(),
        }
    }

    fn sealed(result: &IamResult) -> Value {
        serde_json::from_slice(&result.to_json().unwrap()).unwrap()
    }

    #[test]
    fn user_results_serialise_exactly_as_the_spec() {
        let session = UserSession {
            id: "s1".to_string(),
            ip_address: "10.0.0.1".to_string(),
            user_agent: "curl".to_string(),
            created_at: "c".to_string(),
            last_seen_at: "l".to_string(),
        };
        let detail = IamResult::User(Box::new(UserDetail {
            summary: user_summary(),
            required_actions: vec!["UPDATE_PASSWORD".to_string()],
            sessions: vec![session],
        }));
        let value = sealed(&detail);
        assert_eq!(
            keys(&value),
            [
                "created_at",
                "email",
                "email_verified",
                "enabled",
                "firstname",
                "id",
                "lastname",
                "required_actions",
                "sessions",
                "username"
            ]
        );
        assert_eq!(
            keys(&value["sessions"][0]),
            [
                "created_at",
                "id",
                "ip_address",
                "last_seen_at",
                "user_agent"
            ]
        );

        let page = IamResult::Users(UserPage {
            items: vec![user_summary()],
            next_page: None,
        });
        assert!(sealed(&page).get("next_page").is_none());

        assert_eq!(
            sealed(&IamResult::UserCreated(UserCreated {
                id: "u1".to_string(),
                username: "a@b.test".to_string(),
                temporary_password: "pw".to_string(),
            })),
            json!({ "id": "u1", "username": "a@b.test", "temporary_password": "pw" })
        );
        assert_eq!(
            sealed(&IamResult::PasswordReset(PasswordReset {
                id: "u1".to_string(),
                temporary_password: "pw".to_string(),
            })),
            json!({ "id": "u1", "temporary_password": "pw" })
        );
        assert_eq!(
            sealed(&IamResult::UserRef(UserRef {
                id: "u1".to_string()
            })),
            json!({ "id": "u1" })
        );
        assert_eq!(
            sealed(&IamResult::SessionsRevoked(SessionsRevoked {
                id: "u1".to_string(),
                revoked: 3
            })),
            json!({ "id": "u1", "revoked": 3 })
        );
    }

    #[test]
    fn spec_iam_applications_4_the_sealed_application_answers_have_the_exact_shapes() {
        assert_eq!(
            sealed(&IamResult::ApplicationCreated(ApplicationCreated {
                id: "a1".to_string(),
                client_id: "billing".to_string(),
                client_secret: Some("sec".to_string()),
            })),
            json!({ "id": "a1", "client_id": "billing", "client_secret": "sec" })
        );
        assert_eq!(
            sealed(&IamResult::ApplicationCreated(ApplicationCreated {
                id: "a1".to_string(),
                client_id: "billing".to_string(),
                client_secret: None,
            })),
            json!({ "id": "a1", "client_id": "billing" })
        );
        assert_eq!(
            sealed(&IamResult::ApplicationRef(ApplicationRef {
                id: "a1".to_string()
            })),
            json!({ "id": "a1" })
        );
    }

    #[test]
    fn spec_iam_applications_8_a_created_application_never_prints_its_secret() {
        let created = IamResult::ApplicationCreated(ApplicationCreated {
            id: "a1".to_string(),
            client_id: "billing".to_string(),
            client_secret: Some("client-secret-do-not-print".to_string()),
        });

        let shown = format!("{created:?} {:#?}", created.clone());

        assert!(!shown.contains("client-secret-do-not-print"), "{shown}");
        assert!(!shown.contains("billing"), "{shown}");
    }

    #[test]
    fn user_results_never_print_a_password_or_personal_data() {
        let created = IamResult::UserCreated(UserCreated {
            id: "u1".to_string(),
            username: "alice@acme.test".to_string(),
            temporary_password: "pw-do-not-print".to_string(),
        });
        let reset = IamResult::PasswordReset(PasswordReset {
            id: "u1".to_string(),
            temporary_password: "pw-do-not-print".to_string(),
        });
        let page = IamResult::Users(UserPage {
            items: vec![user_summary()],
            next_page: None,
        });

        for result in [created, reset, page] {
            let shown = format!("{result:?} {:#?}", result.clone());
            for secret in ["pw-do-not-print", "alice", "Alice", "Martin"] {
                assert!(!shown.contains(secret), "{shown}");
            }
        }
    }

    #[test]
    fn admin_access_never_prints_its_secret() {
        let result = IamResult::AdminAccess(AdminAccess {
            client_id: "autharie-admin".to_string(),
            client_secret: "s3cr3t-do-not-print".to_string(),
        });

        let shown = format!("{result:?} {:#?}", result.clone());

        assert!(!shown.contains("s3cr3t"));
        assert!(shown.contains("autharie-admin"));
    }

    #[test]
    fn neither_read_result_type_has_a_place_for_a_secret() {
        let page = IamResult::Applications(ApplicationPage {
            items: vec![summary("1")],
            next_page: None,
        });
        let one = IamResult::Application(Box::new(detail("1")));

        for result in [page, one] {
            let text = String::from_utf8(result.to_json().unwrap()).unwrap();
            assert!(!text.contains("secret"), "{text}");
        }
    }

    #[test]
    fn spec_iam_roles_4_a_role_summary_and_detail_carry_exactly_the_contract_fields() {
        let summary = RoleSummary {
            id: "r1".to_string(),
            name: "Auditor".to_string(),
            description: String::new(),
            permissions: vec!["audit:read".to_string()],
            require_mfa: true,
            created_at: "2026-10-23T10:00:00Z".to_string(),
        };
        let detail = RoleDetail {
            summary: summary.clone(),
            updated_at: "2026-10-24T10:00:00Z".to_string(),
        };

        assert_eq!(
            serde_json::to_value(&summary).unwrap(),
            json!({
                "id": "r1", "name": "Auditor", "description": "",
                "permissions": ["audit:read"], "require_mfa": true,
                "created_at": "2026-10-23T10:00:00Z"
            })
        );
        assert_eq!(
            keys(&serde_json::to_value(&detail).unwrap()),
            [
                "created_at",
                "description",
                "id",
                "name",
                "permissions",
                "require_mfa",
                "updated_at"
            ]
        );
        assert!(!format!("{detail:?}").contains("Auditor"));
        assert!(!format!("{detail:?}").contains("audit:read"));
    }

    #[test]
    fn spec_iam_roles_4_a_page_and_a_reference_are_sealed_in_their_shapes() {
        let page = IamResult::Roles(RolePage {
            items: Vec::new(),
            next_page: Some(2),
        });
        let last = IamResult::Roles(RolePage {
            items: Vec::new(),
            next_page: None,
        });
        let reference = IamResult::RoleRef(RoleRef {
            id: "r1".to_string(),
        });

        let json = |result: &IamResult| {
            serde_json::from_slice::<Value>(&result.to_json().unwrap()).unwrap()
        };
        assert_eq!(json(&page), json!({ "items": [], "next_page": 2 }));
        assert_eq!(json(&last), json!({ "items": [] }));
        assert_eq!(json(&reference), json!({ "id": "r1" }));
    }

    #[test]
    fn spec_iam_organisations_4_a_summary_and_detail_carry_exactly_the_contract_fields() {
        let summary = OrganisationSummary {
            id: "o1".to_string(),
            name: "Acme".to_string(),
            alias: "acme".to_string(),
            description: String::new(),
            domain: "acme.com".to_string(),
            enabled: true,
            redirect_url: String::new(),
            created_at: "2026-10-23T10:00:00Z".to_string(),
        };
        let detail = OrganisationDetail {
            summary: summary.clone(),
            updated_at: "2026-10-24T10:00:00Z".to_string(),
        };

        assert_eq!(
            serde_json::to_value(&summary).unwrap(),
            json!({
                "id": "o1", "name": "Acme", "alias": "acme", "description": "",
                "domain": "acme.com", "enabled": true, "redirect_url": "",
                "created_at": "2026-10-23T10:00:00Z"
            })
        );
        assert_eq!(
            keys(&serde_json::to_value(&detail).unwrap()),
            [
                "alias",
                "created_at",
                "description",
                "domain",
                "enabled",
                "id",
                "name",
                "redirect_url",
                "updated_at"
            ]
        );
        for hidden in ["Acme", "acme"] {
            assert!(!format!("{detail:?}").contains(hidden));
        }
    }

    #[test]
    fn spec_iam_organisations_4_a_page_and_a_reference_are_sealed_in_their_shapes() {
        let page = IamResult::Organisations(OrganisationPage {
            items: Vec::new(),
            next_page: Some(2),
        });
        let last = IamResult::Organisations(OrganisationPage {
            items: Vec::new(),
            next_page: None,
        });
        let reference = IamResult::OrganisationRef(OrganisationRef {
            id: "o1".to_string(),
        });

        let json = |result: &IamResult| {
            serde_json::from_slice::<Value>(&result.to_json().unwrap()).unwrap()
        };
        assert_eq!(json(&page), json!({ "items": [], "next_page": 2 }));
        assert_eq!(json(&last), json!({ "items": [] }));
        assert_eq!(json(&reference), json!({ "id": "o1" }));
    }

    fn template_summary() -> TemplateSummary {
        TemplateSummary {
            id: "t1".to_string(),
            name: "secretname".to_string(),
            email_type: "magic_link".to_string(),
            created_at: "2026-10-23T10:00:00Z".to_string(),
            updated_at: "2026-10-24T10:00:00Z".to_string(),
        }
    }

    #[test]
    fn spec_iam_email_templates_4_the_template_results_carry_exactly_the_contract_shapes() {
        let summary = template_summary();
        let detail = IamResult::Template(Box::new(TemplateDetail {
            summary: summary.clone(),
            mjml: "<mjml/>".to_string(),
            structure: json!({ "children": [] }),
        }));
        let page = IamResult::Templates(TemplatePage {
            items: vec![summary],
            next_page: Some(2),
        });

        assert_eq!(
            sealed(&detail),
            json!({
                "id": "t1", "name": "secretname", "email_type": "magic_link",
                "created_at": "2026-10-23T10:00:00Z", "updated_at": "2026-10-24T10:00:00Z",
                "mjml": "<mjml/>", "structure": { "children": [] }
            })
        );
        assert_eq!(
            sealed(&page)["items"][0],
            json!({
                "id": "t1", "name": "secretname", "email_type": "magic_link",
                "created_at": "2026-10-23T10:00:00Z", "updated_at": "2026-10-24T10:00:00Z"
            })
        );
        assert_eq!(sealed(&page)["next_page"], 2);
        assert_eq!(
            sealed(&IamResult::Variables(Variables {
                variables: vec!["user.email".to_string()]
            })),
            json!({ "variables": ["user.email"] })
        );
        assert_eq!(
            sealed(&IamResult::Exported(Exported {
                format: "mjml".to_string(),
                content: "<mjml/>".to_string()
            })),
            json!({ "format": "mjml", "content": "<mjml/>" })
        );
        assert_eq!(
            sealed(&IamResult::TemplateRef(TemplateRef {
                id: "t1".to_string()
            })),
            json!({ "id": "t1" })
        );
    }

    #[test]
    fn spec_iam_email_templates_4_a_template_result_never_prints_its_content() {
        let detail = IamResult::Template(Box::new(TemplateDetail {
            summary: template_summary(),
            mjml: "secretmjml".to_string(),
            structure: json!({ "k": "secretstructure" }),
        }));
        let page = IamResult::Templates(TemplatePage {
            items: vec![template_summary()],
            next_page: None,
        });
        let exported = IamResult::Exported(Exported {
            format: "json".to_string(),
            content: "secretcontent".to_string(),
        });

        for result in [detail, page, exported] {
            let shown = format!("{result:?} {:#?}", result.clone());
            assert!(!shown.contains("secret"), "{shown}");
        }
    }

    #[test]
    fn spec_iam_portal_pages_4_the_page_results_carry_exactly_the_contract_shapes() {
        let detail = IamResult::Page(Box::new(PageDetail {
            page_type: "login".to_string(),
            tree: json!([{ "k": "secretvalue" }]),
        }));
        assert_eq!(
            sealed(&detail),
            json!({ "page_type": "login", "tree": [{ "k": "secretvalue" }] })
        );
        assert!(!format!("{detail:?} {detail:#?}").contains("secret"));
        assert_eq!(
            sealed(&IamResult::PageRef(PageRef {
                page_type: "login".to_string()
            })),
            json!({ "page_type": "login" })
        );
    }

    #[test]
    fn spec_themes_1_the_theme_results_carry_exactly_the_contract_shapes() {
        let entry = ThemeEntry {
            id: "t1".to_string(),
            name: "Noel".to_string(),
            tokens: json!({ "colors": { "links": "secretcolour" } }),
            live: true,
            customised_pages: vec!["login".to_string(), "forgot_password".to_string()],
        };
        let list = IamResult::Themes(ThemeList {
            active_theme_id: Some("t1".to_string()),
            items: vec![entry],
        });

        assert_eq!(
            sealed(&list),
            json!({
                "active_theme_id": "t1",
                "items": [{
                    "id": "t1", "name": "Noel",
                    "tokens": { "colors": { "links": "secretcolour" } },
                    "live": true, "customised_pages": ["login", "forgot_password"]
                }]
            })
        );
        assert!(!format!("{list:?} {list:#?}").contains("secret"));
        assert_eq!(
            sealed(&IamResult::Themes(ThemeList {
                active_theme_id: None,
                items: Vec::new()
            })),
            json!({ "active_theme_id": null, "items": [] })
        );
        let mut pages = Map::new();
        pages.insert("login".to_string(), json!([{ "type": "secrettree" }]));
        let pack = IamResult::ThemePack(Box::new(ThemePack {
            id: "t1".to_string(),
            name: "Noel".to_string(),
            tokens: json!({ "colors": { "links": "secretcolour" } }),
            live: false,
            customised_pages: vec!["login".to_string(), "consent".to_string()],
            pages,
            omitted_pages: vec!["consent".to_string()],
        }));
        assert_eq!(
            sealed(&pack),
            json!({
                "id": "t1", "name": "Noel",
                "tokens": { "colors": { "links": "secretcolour" } },
                "live": false, "customised_pages": ["login", "consent"],
                "pages": { "login": [{ "type": "secrettree" }] },
                "omitted_pages": ["consent"]
            })
        );
        assert!(!format!("{pack:?} {pack:#?}").contains("secret"));
        assert_eq!(
            sealed(&IamResult::ThemeRef(ThemeRef {
                id: "t1".to_string()
            })),
            json!({ "id": "t1" })
        );
        assert_eq!(sealed(&IamResult::Done(Done {})), json!({}));
    }
}
