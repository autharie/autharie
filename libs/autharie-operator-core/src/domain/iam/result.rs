use std::fmt;

use serde::Serialize;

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
pub struct ApplicationDetail {
    #[serde(flatten)]
    pub summary: ApplicationSummary,
    pub direct_access_grants_enabled: bool,
    pub require_pkce: bool,
    pub token_exchange_enabled: bool,
    pub consent_required: bool,
    pub redirect_uris: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_token_lifetime: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token_lifetime: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id_token_lifetime: Option<i64>,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApplicationPage {
    pub items: Vec<ApplicationSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page: Option<u32>,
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
            .field("identity", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UserPage {
    pub items: Vec<UserSummary>,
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
pub struct UserSession {
    pub id: String,
    pub ip_address: String,
    pub user_agent: String,
    pub created_at: String,
    pub last_seen_at: String,
}

impl fmt::Debug for UserSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("UserSession(<redacted>)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UserDetail {
    #[serde(flatten)]
    pub summary: UserSummary,
    pub required_actions: Vec<String>,
    pub sessions: Vec<UserSession>,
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
            .field("id", &"<redacted>")
            .field("username", &"<redacted>")
            .field("temporary_password", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct UserEnabled {
    pub id: String,
    pub enabled: bool,
}

impl fmt::Debug for UserEnabled {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UserEnabled")
            .field("id", &"<redacted>")
            .field("enabled", &self.enabled)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct UserPasswordReset {
    pub id: String,
    pub temporary_password: String,
}

impl fmt::Debug for UserPasswordReset {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UserPasswordReset")
            .field("id", &"<redacted>")
            .field("temporary_password", &"<redacted>")
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct UserRef {
    pub id: String,
}

impl fmt::Debug for UserRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("UserRef(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct UserSessionsRevoked {
    pub id: String,
    pub revoked: u32,
}

impl fmt::Debug for UserSessionsRevoked {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("UserSessionsRevoked")
            .field("id", &"<redacted>")
            .field("revoked", &self.revoked)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum IamResult {
    Applications(ApplicationPage),
    Application(Box<ApplicationDetail>),
    Users(UserPage),
    AdminAccess(AdminAccess),
    AdminUser(AdminUser),
    UserDetail(Box<UserDetail>),
    UserCreated(UserCreated),
    UserEnabled(UserEnabled),
    UserPasswordReset(UserPasswordReset),
    UserUnlocked(UserRef),
    UserSessionsRevoked(UserSessionsRevoked),
    UserDeleted(UserRef),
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
            redirect_uris: vec!["https://app.example.com/callback".to_string()],
            access_token_lifetime: Some(300),
            refresh_token_lifetime: None,
            id_token_lifetime: None,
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
                "client_id",
                "client_type",
                "consent_required",
                "created_at",
                "direct_access_grants_enabled",
                "enabled",
                "id",
                "name",
                "protocol",
                "public_client",
                "redirect_uris",
                "registration_source",
                "require_pkce",
                "service_account_enabled",
                "token_exchange_enabled",
                "updated_at",
            ]
        );
        assert_eq!(
            value["redirect_uris"],
            json!(["https://app.example.com/callback"])
        );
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
    fn the_user_results_serialise_to_the_frozen_json() {
        let detail = IamResult::UserDetail(Box::new(UserDetail {
            summary: UserSummary {
                id: "u1".to_string(),
                username: "ann".to_string(),
                email: "ann@acme.test".to_string(),
                firstname: String::new(),
                lastname: String::new(),
                enabled: true,
                email_verified: false,
                created_at: "t".to_string(),
            },
            required_actions: vec!["UPDATE_PASSWORD".to_string()],
            sessions: vec![UserSession {
                id: "s1".to_string(),
                ip_address: "1.2.3.4".to_string(),
                user_agent: String::new(),
                created_at: "t".to_string(),
                last_seen_at: "t".to_string(),
            }],
        }));
        let to_value = |result: &IamResult| {
            serde_json::from_slice::<Value>(&result.to_json().unwrap()).unwrap()
        };

        assert_eq!(
            to_value(&detail),
            json!({
                "id": "u1", "username": "ann", "email": "ann@acme.test",
                "firstname": "", "lastname": "", "enabled": true,
                "email_verified": false, "created_at": "t",
                "required_actions": ["UPDATE_PASSWORD"],
                "sessions": [{
                    "id": "s1", "ip_address": "1.2.3.4", "user_agent": "",
                    "created_at": "t", "last_seen_at": "t"
                }]
            })
        );
        assert_eq!(
            to_value(&IamResult::UserCreated(UserCreated {
                id: "u1".to_string(),
                username: "ann".to_string(),
                temporary_password: "pw".to_string()
            })),
            json!({ "id": "u1", "username": "ann", "temporary_password": "pw" })
        );
        assert_eq!(
            to_value(&IamResult::UserEnabled(UserEnabled {
                id: "u1".to_string(),
                enabled: false
            })),
            json!({ "id": "u1", "enabled": false })
        );
        assert_eq!(
            to_value(&IamResult::UserPasswordReset(UserPasswordReset {
                id: "u1".to_string(),
                temporary_password: "pw".to_string()
            })),
            json!({ "id": "u1", "temporary_password": "pw" })
        );
        assert_eq!(
            to_value(&IamResult::UserUnlocked(UserRef {
                id: "u1".to_string()
            })),
            json!({ "id": "u1" })
        );
        assert_eq!(
            to_value(&IamResult::UserDeleted(UserRef {
                id: "u1".to_string()
            })),
            json!({ "id": "u1" })
        );
        assert_eq!(
            to_value(&IamResult::UserSessionsRevoked(UserSessionsRevoked {
                id: "u1".to_string(),
                revoked: 3
            })),
            json!({ "id": "u1", "revoked": 3 })
        );
    }

    #[test]
    fn a_temporary_password_never_prints() {
        let created = IamResult::UserCreated(UserCreated {
            id: "u1".to_string(),
            username: "ann".to_string(),
            temporary_password: "temp-do-not-print".to_string(),
        });
        let reset = IamResult::UserPasswordReset(UserPasswordReset {
            id: "u1".to_string(),
            temporary_password: "temp-do-not-print".to_string(),
        });

        let shown = format!("{created:?} {reset:?} {created:#?}");

        assert!(!shown.contains("temp-do-not-print"));
        assert!(!shown.contains("ann"));
    }
}
