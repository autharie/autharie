use std::num::NonZeroU32;

use uuid::Uuid;

use super::{IamError, IamRealm};

pub const MAX_PAGE_SIZE: u32 = 50;
pub const DEFAULT_PAGE_SIZE: u32 = 25;
pub const MAX_SEARCH_CHARS: usize = 100;
pub const MAX_DISPLAY_NAME_CHARS: usize = 100;
pub const MAX_EMAIL_CHARS: usize = 254;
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
}

impl IamOperationKind {
    pub const ALL: [Self; 13] = [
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
            _ => None,
        }
    }

    pub fn access(&self) -> IamAccess {
        match self {
            Self::ApplicationsList | Self::ApplicationsGet | Self::UsersList | Self::UsersGet => {
                IamAccess::Read
            }
            Self::AdminAccessIssue
            | Self::AdminUserIssue
            | Self::RealmsCreate
            | Self::UsersCreate
            | Self::UsersSetEnabled
            | Self::UsersResetPassword
            | Self::UsersUnlock
            | Self::UsersRevokeSessions
            | Self::UsersDelete => IamAccess::Write,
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
                | IamOperationKind::UsersDelete => kind,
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
        assert_eq!(IamOperationKind::parse("applications.delete"), None);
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
}
