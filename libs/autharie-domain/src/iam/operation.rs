use std::{fmt, num::NonZeroU32};

use uuid::Uuid;

use super::IamError;

pub const MAX_PAGE_SIZE: u32 = 50;
pub const DEFAULT_PAGE_SIZE: u32 = 25;
pub const MAX_SEARCH_CHARS: usize = 100;
pub const MAX_EMAIL_CHARS: usize = 254;
pub const MAX_USERNAME_CHARS: usize = 100;
pub const MAX_PERSON_NAME_CHARS: usize = 100;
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
    UsersList,
    UsersGet,
    UsersCreate,
    UsersSetEnabled,
    UsersResetPassword,
    UsersUnlock,
    UsersRevokeSessions,
    UsersDelete,
    AdminAccessIssue,
    AdminUserIssue,
}

impl IamOperationKind {
    pub const ALL: [Self; 12] = [
        Self::ApplicationsList,
        Self::ApplicationsGet,
        Self::UsersList,
        Self::UsersGet,
        Self::UsersCreate,
        Self::UsersSetEnabled,
        Self::UsersResetPassword,
        Self::UsersUnlock,
        Self::UsersRevokeSessions,
        Self::UsersDelete,
        Self::AdminAccessIssue,
        Self::AdminUserIssue,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ApplicationsList => "applications.list",
            Self::ApplicationsGet => "applications.get",
            Self::UsersList => "users.list",
            Self::UsersGet => "users.get",
            Self::UsersCreate => "users.create",
            Self::UsersSetEnabled => "users.set_enabled",
            Self::UsersResetPassword => "users.reset_password",
            Self::UsersUnlock => "users.unlock",
            Self::UsersRevokeSessions => "users.revoke_sessions",
            Self::UsersDelete => "users.delete",
            Self::AdminAccessIssue => "admin_access.issue",
            Self::AdminUserIssue => "admin_user.issue",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "applications.list" => Some(Self::ApplicationsList),
            "applications.get" => Some(Self::ApplicationsGet),
            "users.list" => Some(Self::UsersList),
            "users.get" => Some(Self::UsersGet),
            "users.create" => Some(Self::UsersCreate),
            "users.set_enabled" => Some(Self::UsersSetEnabled),
            "users.reset_password" => Some(Self::UsersResetPassword),
            "users.unlock" => Some(Self::UsersUnlock),
            "users.revoke_sessions" => Some(Self::UsersRevokeSessions),
            "users.delete" => Some(Self::UsersDelete),
            "admin_access.issue" => Some(Self::AdminAccessIssue),
            "admin_user.issue" => Some(Self::AdminUserIssue),
            _ => None,
        }
    }

    pub fn access(&self) -> IamAccess {
        match self {
            Self::ApplicationsList | Self::ApplicationsGet | Self::UsersList | Self::UsersGet => {
                IamAccess::Read
            }
            Self::UsersCreate
            | Self::UsersSetEnabled
            | Self::UsersResetPassword
            | Self::UsersUnlock
            | Self::UsersRevokeSessions
            | Self::UsersDelete
            | Self::AdminAccessIssue
            | Self::AdminUserIssue => IamAccess::Write,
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

#[derive(Clone, PartialEq, Eq)]
pub struct SearchTerm(String);

impl fmt::Debug for SearchTerm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SearchTerm(<redacted>)")
    }
}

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

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct UserId(Uuid);

impl UserId {
    pub fn parse(value: Uuid) -> Self {
        Self(value)
    }

    pub fn value(&self) -> Uuid {
        self.0
    }
}

impl fmt::Debug for UserId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UserId(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Email(String);

impl Email {
    pub fn parse(value: &str) -> Result<Self, IamError> {
        let value = value.trim();

        if value.is_empty() || value.chars().count() > MAX_EMAIL_CHARS {
            return Err(IamError::invalid(format!(
                "an email is 1 to {MAX_EMAIL_CHARS} characters"
            )));
        }
        if value.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(IamError::invalid(
                "an email may not hold spaces or control characters",
            ));
        }
        match value.split_once('@') {
            Some((local, domain))
                if !local.is_empty() && !domain.is_empty() && !domain.contains('@') =>
            {
                Ok(Self(value.to_string()))
            }
            _ => Err(IamError::invalid("an email holds exactly one '@'")),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Email {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Email(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Username(String);

impl Username {
    pub fn parse(value: &str) -> Result<Option<Self>, IamError> {
        let value = value.trim();

        if value.is_empty() {
            return Ok(None);
        }
        if value.chars().count() > MAX_USERNAME_CHARS {
            return Err(IamError::invalid(format!(
                "a username is at most {MAX_USERNAME_CHARS} characters"
            )));
        }
        if value.chars().any(char::is_control) {
            return Err(IamError::invalid(
                "a username may not hold control characters",
            ));
        }

        Ok(Some(Self(value.to_string())))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Username {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Username(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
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

impl fmt::Debug for PersonName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PersonName(<redacted>)")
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
    UsersList {
        page: Page,
        limit: PageSize,
        search: Option<SearchTerm>,
    },
    UsersGet {
        id: UserId,
    },
    UsersCreate {
        email: Email,
        username: Option<Username>,
        firstname: Option<PersonName>,
        lastname: Option<PersonName>,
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
    AdminAccessIssue,
    AdminUserIssue,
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
        username: Option<&str>,
        firstname: Option<&str>,
        lastname: Option<&str>,
    ) -> Result<Self, IamError> {
        Ok(Self::UsersCreate {
            email: Email::parse(email)?,
            username: username.map(Username::parse).transpose()?.flatten(),
            firstname: firstname.map(PersonName::parse).transpose()?.flatten(),
            lastname: lastname.map(PersonName::parse).transpose()?.flatten(),
        })
    }

    pub fn kind(&self) -> IamOperationKind {
        match self {
            Self::ApplicationsList { .. } => IamOperationKind::ApplicationsList,
            Self::ApplicationsGet { .. } => IamOperationKind::ApplicationsGet,
            Self::UsersList { .. } => IamOperationKind::UsersList,
            Self::UsersGet { .. } => IamOperationKind::UsersGet,
            Self::UsersCreate { .. } => IamOperationKind::UsersCreate,
            Self::UsersSetEnabled { .. } => IamOperationKind::UsersSetEnabled,
            Self::UsersResetPassword { .. } => IamOperationKind::UsersResetPassword,
            Self::UsersUnlock { .. } => IamOperationKind::UsersUnlock,
            Self::UsersRevokeSessions { .. } => IamOperationKind::UsersRevokeSessions,
            Self::UsersDelete { .. } => IamOperationKind::UsersDelete,
            Self::AdminAccessIssue => IamOperationKind::AdminAccessIssue,
            Self::AdminUserIssue => IamOperationKind::AdminUserIssue,
        }
    }

    pub fn check_realm(&self, realm: &str) -> Result<(), IamError> {
        match self {
            Self::AdminAccessIssue | Self::AdminUserIssue if realm != ADMIN_ACCESS_REALM => {
                Err(IamError::invalid(format!(
                    "admin access is issued in the realm '{ADMIN_ACCESS_REALM}' only"
                )))
            }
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
                | IamOperationKind::UsersList
                | IamOperationKind::UsersGet
                | IamOperationKind::UsersCreate
                | IamOperationKind::UsersSetEnabled
                | IamOperationKind::UsersResetPassword
                | IamOperationKind::UsersUnlock
                | IamOperationKind::UsersRevokeSessions
                | IamOperationKind::UsersDelete
                | IamOperationKind::AdminAccessIssue
                | IamOperationKind::AdminUserIssue => kind,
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
    fn listing_users_reads_and_paginates_like_applications() {
        let operation = IamOperation::users_list(Some(2), Some(10), Some(" ann ")).unwrap();

        assert_eq!(operation.kind(), IamOperationKind::UsersList);
        assert_eq!(IamOperationKind::UsersList.as_str(), "users.list");
        assert_eq!(operation.access(), IamAccess::Read);
        assert!(IamOperation::users_list(Some(0), None, None).is_err());
        assert!(IamOperation::users_list(None, Some(51), None).is_err());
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
        assert_eq!(IamOperationKind::parse("applications.delete"), None);
        assert_eq!(IamOperationKind::parse("/realms/master/clients"), None);
    }

    #[test]
    fn only_getting_a_user_reads_the_other_user_operations_write() {
        let id = UserId::parse(Uuid::nil());
        let create = IamOperation::users_create("a@b.test", None, None, None).unwrap();
        let operations = [
            (IamOperation::UsersGet { id }, IamAccess::Read),
            (create, IamAccess::Write),
            (
                IamOperation::UsersSetEnabled { id, enabled: false },
                IamAccess::Write,
            ),
            (IamOperation::UsersResetPassword { id }, IamAccess::Write),
            (IamOperation::UsersUnlock { id }, IamAccess::Write),
            (IamOperation::UsersRevokeSessions { id }, IamAccess::Write),
            (IamOperation::UsersDelete { id }, IamAccess::Write),
        ];

        for (operation, access) in operations {
            assert_eq!(operation.access(), access, "{}", operation.kind().as_str());
            assert_eq!(operation.kind().access(), access);
            assert!(operation.check_realm("customers").is_ok());
            assert_eq!(
                IamOperationKind::parse(operation.kind().as_str()),
                Some(operation.kind())
            );
        }
    }

    #[test]
    fn an_email_holds_one_at_sign_and_at_most_254_characters() {
        assert_eq!(Email::parse(" a@b.test ").unwrap().as_str(), "a@b.test");
        let long = format!("{}@b.c", "a".repeat(MAX_EMAIL_CHARS - 4));
        assert!(Email::parse(&long).is_ok());
        assert!(Email::parse(&format!("a{long}")).is_err());
        for bad in [
            "",
            "  ",
            "no-at",
            "a@b@c",
            "@b.test",
            "a@",
            "a b@c.test",
            "a@b\n.test",
        ] {
            assert!(Email::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_username_and_a_name_are_bounded_blank_means_absent() {
        assert_eq!(Username::parse(" ").unwrap(), None);
        assert_eq!(PersonName::parse("").unwrap(), None);
        assert!(
            Username::parse(&"u".repeat(MAX_USERNAME_CHARS))
                .unwrap()
                .is_some()
        );
        assert!(Username::parse(&"u".repeat(MAX_USERNAME_CHARS + 1)).is_err());
        assert!(
            PersonName::parse(&"n".repeat(MAX_PERSON_NAME_CHARS))
                .unwrap()
                .is_some()
        );
        assert!(PersonName::parse(&"n".repeat(MAX_PERSON_NAME_CHARS + 1)).is_err());
        assert!(PersonName::parse("a\tb").is_err());
        assert!(
            IamOperation::users_create("a@b.test", Some(&"u".repeat(101)), None, None).is_err()
        );
        assert!(
            IamOperation::users_create("a@b.test", None, Some(&"n".repeat(101)), None).is_err()
        );
        assert!(
            IamOperation::users_create("a@b.test", None, None, Some(&"n".repeat(101))).is_err()
        );
    }

    #[test]
    fn personal_data_stays_out_of_debug() {
        let id = Uuid::from_u128(0xfeed);
        let operation = IamOperation::users_create(
            "canary@acme.test",
            Some("canary-user"),
            Some("Zebulon"),
            Some("Quixote"),
        )
        .unwrap();
        let shown = format!(
            "{operation:?} {:?} {:?}",
            IamOperation::UsersDelete {
                id: UserId::parse(id)
            },
            IamOperation::users_list(None, None, Some("canary-search")).unwrap()
        );

        for secret in [
            "canary",
            "Zebulon",
            "Quixote",
            "canary-search",
            &id.to_string(),
            &format!("{:?}", id.as_u128()),
        ] {
            assert!(!shown.contains(secret), "{secret} in {shown}");
        }
    }
}
