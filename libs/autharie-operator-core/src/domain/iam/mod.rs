pub mod envelope;
pub mod ports;
pub mod result;
pub mod service;

use std::fmt;

use serde::Deserialize;
use uuid::Uuid;

pub const MAX_PAGE_SIZE: u32 = 50;
pub const DEFAULT_PAGE_SIZE: u32 = 25;
pub const MAX_RESULT_BYTES: usize = 512 * 1024;
const MAX_SEARCH_CHARS: usize = 256;
const MAX_EMAIL_CHARS: usize = 254;
const MAX_USERNAME_CHARS: usize = 100;
const MAX_NAME_CHARS: usize = 100;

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

impl AdminEmail {
    pub fn parse(raw: &str) -> Result<Self, IamError> {
        let email = raw.trim();
        let well_formed = email
            .split_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && !domain.is_empty());

        if !well_formed
            || email.chars().count() > MAX_EMAIL_CHARS
            || email.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(IamError::rejected("the admin user needs a valid email"));
        }

        Ok(Self(email.to_string()))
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct UserId(Uuid);

impl UserId {
    pub fn get(self) -> Uuid {
        self.0
    }
}

impl From<Uuid> for UserId {
    fn from(id: Uuid) -> Self {
        Self(id)
    }
}

impl fmt::Debug for UserId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("UserId(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct UserEmail(AdminEmail);

impl UserEmail {
    fn parse(raw: &str) -> Result<Self, IamError> {
        let invalid = || IamError::rejected("the user needs a valid email");
        let email = AdminEmail::parse(raw).map_err(|_| invalid())?;
        if email.as_str().matches('@').count() != 1 {
            return Err(invalid());
        }
        Ok(Self(email))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for UserEmail {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("UserEmail(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Username(String);

impl Username {
    fn parse(raw: &str) -> Result<Self, IamError> {
        let name = raw.trim();
        if name.is_empty()
            || name.chars().count() > MAX_USERNAME_CHARS
            || name.chars().any(char::is_control)
        {
            return Err(IamError::rejected("the username is not valid"));
        }
        Ok(Self(name.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Username {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Username(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct PersonName(String);

impl PersonName {
    fn parse(raw: &str) -> Result<Option<Self>, IamError> {
        let name = raw.trim();
        if name.is_empty() {
            return Ok(None);
        }
        if name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
            return Err(IamError::rejected("the name is not valid"));
        }
        Ok(Some(Self(name.to_string())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for PersonName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PersonName(<redacted>)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewUser {
    pub email: UserEmail,
    pub username: Option<Username>,
    pub firstname: Option<PersonName>,
    pub lastname: Option<PersonName>,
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
    UsersList {
        page: PageNumber,
        limit: PageSize,
        search: Option<SearchTerm>,
    },
    AdminAccessIssue,
    AdminUserIssue {
        email: AdminEmail,
    },
    UsersGet {
        id: UserId,
    },
    UsersCreate {
        user: NewUser,
    },
    UsersSetEnabled {
        id: UserId,
        enabled: bool,
    },
    UsersResetPassword {
        id: UserId,
    },
    UsersUnlock {
        id: UserId,
    },
    UsersRevokeSessions {
        id: UserId,
    },
    UsersDelete {
        id: UserId,
    },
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
    #[serde(rename = "users.list")]
    UsersList {
        #[serde(default = "first_page")]
        page: u32,
        #[serde(default = "default_page_size")]
        limit: u32,
        #[serde(default)]
        search: Option<String>,
    },
    #[serde(rename = "admin_access.issue")]
    AdminAccessIssue,
    #[serde(rename = "admin_user.issue")]
    AdminUserIssue { email: String },
}

#[derive(Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
enum RawUserOperation {
    #[serde(rename = "users.get")]
    Get { id: Uuid },
    #[serde(rename = "users.create")]
    Create {
        email: String,
        #[serde(default)]
        username: Option<String>,
        #[serde(default)]
        firstname: Option<String>,
        #[serde(default)]
        lastname: Option<String>,
    },
    #[serde(rename = "users.set_enabled")]
    SetEnabled { id: Uuid, enabled: bool },
    #[serde(rename = "users.reset_password")]
    ResetPassword { id: Uuid },
    #[serde(rename = "users.unlock")]
    Unlock { id: Uuid },
    #[serde(rename = "users.revoke_sessions")]
    RevokeSessions { id: Uuid },
    #[serde(rename = "users.delete")]
    Delete { id: Uuid },
}

fn first_page() -> u32 {
    1
}

fn default_page_size() -> u32 {
    DEFAULT_PAGE_SIZE
}

impl RawUserOperation {
    fn into_operation(self) -> Result<IamOperation, IamError> {
        Ok(match self {
            RawUserOperation::Get { id } => IamOperation::UsersGet { id: UserId(id) },
            RawUserOperation::Create {
                email,
                username,
                firstname,
                lastname,
            } => IamOperation::UsersCreate {
                user: NewUser {
                    email: UserEmail::parse(&email)?,
                    username: username.as_deref().map(Username::parse).transpose()?,
                    firstname: firstname
                        .as_deref()
                        .map(PersonName::parse)
                        .transpose()?
                        .flatten(),
                    lastname: lastname
                        .as_deref()
                        .map(PersonName::parse)
                        .transpose()?
                        .flatten(),
                },
            },
            RawUserOperation::SetEnabled { id, enabled } => IamOperation::UsersSetEnabled {
                id: UserId(id),
                enabled,
            },
            RawUserOperation::ResetPassword { id } => {
                IamOperation::UsersResetPassword { id: UserId(id) }
            }
            RawUserOperation::Unlock { id } => IamOperation::UsersUnlock { id: UserId(id) },
            RawUserOperation::RevokeSessions { id } => {
                IamOperation::UsersRevokeSessions { id: UserId(id) }
            }
            RawUserOperation::Delete { id } => IamOperation::UsersDelete { id: UserId(id) },
        })
    }
}

impl TryFrom<&str> for IamOperation {
    type Error = IamError;

    fn try_from(raw: &str) -> Result<Self, Self::Error> {
        if let Ok(user) = serde_json::from_str::<RawUserOperation>(raw) {
            return user.into_operation();
        }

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
            RawOperation::AdminAccessIssue => Self::AdminAccessIssue,
            RawOperation::AdminUserIssue { email } => Self::AdminUserIssue {
                email: AdminEmail::parse(&email)?,
            },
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
    use super::*;

    const ID: &str = "0b9ad3c4-4a5f-4c3b-8d57-0b2d6d9e1a11";

    fn list(page: u32, limit: u32) -> IamOperation {
        IamOperation::try_from(
            format!(r#"{{"type":"applications.list","page":{page},"limit":{limit}}}"#).as_str(),
        )
        .expect("parsed")
    }

    #[test]
    fn a_list_without_page_or_limit_takes_the_defaults() {
        let operation = IamOperation::try_from(r#"{"type":"applications.list"}"#).unwrap();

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
        let kept = IamOperation::try_from(r#"{"type":"applications.list","search":"  web  "}"#);
        let blank = IamOperation::try_from(r#"{"type":"applications.list","search":"   "}"#);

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
            IamOperation::try_from(r#"{"type":"applications.list","search":"jane.doe"}"#).unwrap();

        assert!(!format!("{operation:?}").contains("jane.doe"));
    }

    #[test]
    fn a_search_term_over_the_cap_is_refused() {
        let raw = format!(
            r#"{{"type":"applications.list","search":"{}"}}"#,
            "a".repeat(MAX_SEARCH_CHARS + 1)
        );

        assert!(matches!(
            IamOperation::try_from(raw.as_str()),
            Err(IamError::Rejected { .. })
        ));
    }

    #[test]
    fn a_get_carries_the_application_uuid() {
        let operation = IamOperation::try_from(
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
            IamOperation::try_from(r#"{"type":"admin_access.issue"}"#).unwrap(),
            IamOperation::AdminAccessIssue
        );
    }

    #[test]
    fn issuing_an_admin_user_carries_a_valid_email() {
        assert_eq!(
            IamOperation::try_from(r#"{"type":"admin_user.issue","email":"alice@acme.test"}"#)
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
            assert!(IamOperation::try_from(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn an_admin_email_never_reaches_a_log_line() {
        let email = AdminEmail::parse("alice@acme.test").unwrap();

        assert!(!format!("{email:?}").contains("alice"));
    }

    #[test]
    fn only_the_named_operations_exist() {
        for raw in [
            r#"{"type":"applications.delete","id":"x"}"#,
            r#"{"type":"users.purge","id":"x"}"#,
            r#"{"type":"users.delete"}"#,
            r#"{"type":"applications.get","id":"../../admin"}"#,
            r#"{"type":"applications.get"}"#,
            r#"{"path":"/realms/master/clients"}"#,
            "not json",
            "",
        ] {
            assert!(
                matches!(IamOperation::try_from(raw), Err(IamError::Rejected { .. })),
                "{raw}"
            );
        }
    }

    fn user_operation(value: serde_json::Value) -> Result<IamOperation, IamError> {
        IamOperation::try_from(value.to_string().as_str())
    }

    #[test]
    fn every_user_operation_with_an_id_parses() {
        for name in [
            "users.get",
            "users.reset_password",
            "users.unlock",
            "users.revoke_sessions",
            "users.delete",
        ] {
            let operation = user_operation(serde_json::json!({ "type": name, "id": ID }));
            assert!(operation.is_ok(), "{name}");
        }
        assert_eq!(
            user_operation(
                serde_json::json!({ "type": "users.set_enabled", "id": ID, "enabled": false })
            )
            .unwrap(),
            IamOperation::UsersSetEnabled {
                id: UserId(Uuid::parse_str(ID).unwrap()),
                enabled: false
            }
        );
    }

    #[test]
    fn a_user_operation_refuses_unknown_fields_a_bad_id_and_a_missing_parameter() {
        for value in [
            serde_json::json!({ "type": "users.get", "id": ID, "extra": 1 }),
            serde_json::json!({ "type": "users.delete", "id": "../x" }),
            serde_json::json!({ "type": "users.unlock" }),
            serde_json::json!({ "type": "users.set_enabled", "id": ID }),
            serde_json::json!({ "type": "users.set_enabled", "id": ID, "enabled": "yes" }),
            serde_json::json!({ "type": "users.create" }),
            serde_json::json!({ "type": "users.create", "email": "a@b.test", "password": "x" }),
        ] {
            assert!(
                matches!(
                    user_operation(value.clone()),
                    Err(IamError::Rejected { .. })
                ),
                "{value}"
            );
        }
    }

    #[test]
    fn a_created_user_keeps_a_valid_email_and_bounded_names() {
        let IamOperation::UsersCreate { user } = user_operation(serde_json::json!({
            "type": "users.create",
            "email": " ann@acme.test ",
            "firstname": " Ann ",
            "lastname": "  "
        }))
        .unwrap() else {
            panic!("a create");
        };

        assert_eq!(user.email.as_str(), "ann@acme.test");
        assert_eq!(user.username, None);
        assert_eq!(user.firstname.as_ref().map(PersonName::as_str), Some("Ann"));
        assert_eq!(user.lastname, None);

        let long = "a".repeat(101);
        for value in [
            serde_json::json!({ "type": "users.create", "email": "" }),
            serde_json::json!({ "type": "users.create", "email": "no-at" }),
            serde_json::json!({ "type": "users.create", "email": "a@b@c.test" }),
            serde_json::json!({ "type": "users.create", "email": format!("{}@b.test", "a".repeat(250)) }),
            serde_json::json!({ "type": "users.create", "email": "a@b.test", "username": "" }),
            serde_json::json!({ "type": "users.create", "email": "a@b.test", "username": long }),
            serde_json::json!({ "type": "users.create", "email": "a@b.test", "firstname": long }),
            serde_json::json!({ "type": "users.create", "email": "a@b.test", "lastname": long }),
        ] {
            assert!(user_operation(value.clone()).is_err(), "{value}");
        }
    }

    #[test]
    fn user_parameters_never_reach_a_log_line() {
        let create = user_operation(serde_json::json!({
            "type": "users.create",
            "email": "ann.secret@acme.test",
            "username": "annsecret",
            "firstname": "Annfirst",
            "lastname": "Annlast"
        }))
        .unwrap();
        let get = user_operation(serde_json::json!({ "type": "users.get", "id": ID })).unwrap();

        let shown = format!("{create:?} {get:?}");

        for secret in ["secret", "Annfirst", "Annlast", ID] {
            assert!(!shown.contains(secret), "{secret}");
        }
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
}
