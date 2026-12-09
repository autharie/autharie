use std::sync::Mutex;

use autharie_auth::{ApiToken, Identity, User as AuthUser};
use autharie_permission::Permissions;
use chrono::{DateTime, Duration, Utc};

use super::{
    service::{ApiTokenAuthentication, ApiTokenServiceImpl, refuse_api_token},
    *,
};
use crate::{
    CoreError,
    api_tokens::ports::{ApiTokenAuthenticator, ApiTokenRepository, ApiTokenService},
    organisation::OrganisationId,
    role::{
        Role, RoleId,
        ports::{PermissionProvider, RoleRepository},
    },
    user::{User, UserId, ports::UserRepository},
};

const ORGANISATION: Uuid = Uuid::from_u128(1);
const CREATOR: Uuid = Uuid::from_u128(2);
const ROLE: Uuid = Uuid::from_u128(3);

fn secret() -> ApiTokenSecret {
    ApiTokenSecret::generate().expect("a secret")
}

#[test]
fn a_secret_is_the_prefix_and_43_url_safe_characters() {
    let secret = secret();
    let value = secret.expose();
    let body = value.strip_prefix("aut_").expect("prefixed");

    assert_eq!(value.len(), 47);
    assert_eq!(body.len(), 43);
    assert!(
        body.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    );
    assert!(!value.contains('='));
}

#[test]
fn two_secrets_differ() {
    assert_ne!(secret().expose(), secret().expose());
}

#[test]
fn a_generated_secret_parses_back() {
    let secret = secret();

    let parsed = ApiTokenSecret::parse(secret.expose()).expect("parses");

    assert_eq!(parsed.expose(), secret.expose());
}

#[test]
fn a_malformed_secret_does_not_parse() {
    let good = secret();
    let body = good.expose().trim_start_matches("aut_");

    assert!(ApiTokenSecret::parse("").is_none());
    assert!(ApiTokenSecret::parse("aut_").is_none());
    assert!(ApiTokenSecret::parse("aut_short").is_none());
    assert!(ApiTokenSecret::parse(body).is_none());
    assert!(ApiTokenSecret::parse(&format!("AUT_{body}")).is_none());
    assert!(ApiTokenSecret::parse(&format!("aut_{body}x")).is_none());
    assert!(ApiTokenSecret::parse(&format!("aut_{}", &body[..42])).is_none());
    assert!(ApiTokenSecret::parse(&format!("aut_{}+", &body[..42])).is_none());
    assert!(ApiTokenSecret::parse(&format!("aut_{}=", &body[..42])).is_none());
    assert!(ApiTokenSecret::parse(&format!(" aut_{body}")).is_none());
}

#[test]
fn the_hash_is_the_sha256_of_the_whole_secret() {
    let secret =
        ApiTokenSecret::parse("aut_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").expect("parses");

    let expected = Sha256::digest(b"aut_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");

    assert_eq!(secret.hash().as_bytes(), expected.as_slice());
    assert_eq!(secret.hash().as_bytes().len(), 32);
    assert_ne!(secret.hash(), self::secret().hash());
}

#[test]
fn a_secret_never_shows_in_debug_output() {
    let secret = secret();
    let created = CreatedApiToken {
        token: view(),
        secret: ApiTokenSecret::parse(secret.expose()).expect("parses"),
    };

    assert!(!format!("{secret:?}").contains(secret.expose()));
    assert!(!format!("{created:?}").contains(secret.expose()));
    assert!(!format!("{:?}", secret.hash()).contains("["));
}

#[test]
fn a_name_is_trimmed_and_bounded() {
    assert_eq!(TokenName::parse("  ci  ").unwrap().as_str(), "ci");
    assert!(TokenName::parse("").is_err());
    assert!(TokenName::parse("   ").is_err());
    assert!(TokenName::parse(&"a".repeat(64)).is_ok());
    assert!(TokenName::parse(&"a".repeat(65)).is_err());
    assert!(TokenName::parse(&"é".repeat(64)).is_ok());
    assert!(TokenName::parse(&"é".repeat(65)).is_err());
}

#[test]
fn a_name_has_no_control_character() {
    assert!(TokenName::parse("a\nb").is_err());
    assert!(TokenName::parse("a\tb").is_err());
    assert!(TokenName::parse("a\u{0}b").is_err());
    assert!(TokenName::parse("a\u{7f}b").is_err());
    assert!(TokenName::parse("a b-c_d").is_ok());
}

#[test]
fn only_30_90_365_days_or_never_are_accepted() {
    assert_eq!(Expiry::from_days(Some(30)), Ok(Expiry::Days30));
    assert_eq!(Expiry::from_days(Some(90)), Ok(Expiry::Days90));
    assert_eq!(Expiry::from_days(Some(365)), Ok(Expiry::Days365));
    assert_eq!(Expiry::from_days(None), Ok(Expiry::Never));
    for refused in [0, 1, 29, 31, 366, -30, i64::MAX] {
        assert!(Expiry::from_days(Some(refused)).is_err(), "{refused}");
    }
}

#[test]
fn expiry_is_creation_plus_the_days() {
    let now = Utc::now();

    assert_eq!(
        Expiry::Days30.expires_at(now),
        Some(now + Duration::days(30))
    );
    assert_eq!(
        Expiry::Days90.expires_at(now),
        Some(now + Duration::days(90))
    );
    assert_eq!(
        Expiry::Days365.expires_at(now),
        Some(now + Duration::days(365))
    );
    assert_eq!(Expiry::Never.expires_at(now), None);
}

#[test]
fn a_token_expires_at_its_expiry_and_not_a_moment_before() {
    let now = Utc::now();
    let mut stored = stored(None, None);

    assert!(stored.is_usable_at(now));

    stored.expires_at = Some(now + Duration::seconds(1));
    assert!(stored.is_usable_at(now));

    stored.expires_at = Some(now);
    assert!(!stored.is_usable_at(now));

    stored.expires_at = Some(now - Duration::seconds(1));
    assert!(!stored.is_usable_at(now));
}

#[test]
fn a_revoked_token_is_not_usable() {
    assert!(!stored(None, Some(Utc::now())).is_usable_at(Utc::now()));
}

#[test]
fn an_owner_creator_leaves_the_role_whole() {
    let role = Permissions::VIEW_INSTANCES | Permissions::MANAGE_MEMBERS;

    assert_eq!(
        effective_permissions(role, Permissions::ADMINISTRATOR),
        role
    );
    assert!(creator_holds(Permissions::ADMINISTRATOR, role));
    assert!(creator_holds(
        Permissions::ADMINISTRATOR,
        Permissions::ADMINISTRATOR
    ));
}

#[test]
fn a_member_creator_caps_the_role() {
    let role = Permissions::VIEW_INSTANCES | Permissions::MANAGE_MEMBERS;
    let creator = Permissions::VIEW_INSTANCES | Permissions::VIEW_MEMBERS;

    assert_eq!(
        effective_permissions(role, creator),
        Permissions::VIEW_INSTANCES
    );
    assert!(!creator_holds(creator, role));
    assert!(creator_holds(creator, Permissions::VIEW_INSTANCES));
}

#[test]
fn a_creator_without_the_administrator_bit_cannot_confer_it() {
    let creator = Permissions::all() & !Permissions::ADMINISTRATOR;

    assert!(!creator_holds(creator, Permissions::ADMINISTRATOR));
    assert!(
        !effective_permissions(Permissions::ADMINISTRATOR, creator)
            .contains(Permissions::ADMINISTRATOR)
    );
}

#[test]
fn a_creator_who_lost_everything_leaves_the_token_nothing() {
    let role = Permissions::VIEW_INSTANCES | Permissions::MANAGE_MEMBERS;

    assert!(effective_permissions(role, Permissions::empty()).is_empty());
}

#[test]
fn a_demoted_creator_lowers_the_token() {
    let role = Permissions::VIEW_INSTANCES | Permissions::MANAGE_MEMBERS;

    let before = effective_permissions(role, role);
    let after = effective_permissions(role, Permissions::VIEW_INSTANCES);

    assert_eq!(before, role);
    assert_eq!(after, Permissions::VIEW_INSTANCES);
}

#[test]
fn a_changed_role_changes_the_token() {
    let creator = Permissions::ADMINISTRATOR;

    assert_eq!(
        effective_permissions(Permissions::VIEW_INSTANCES, creator),
        Permissions::VIEW_INSTANCES
    );
    assert_eq!(
        effective_permissions(Permissions::VIEW_MEMBERS, creator),
        Permissions::VIEW_MEMBERS
    );
}

fn view() -> ApiTokenView {
    ApiTokenView {
        id: ApiTokenId(Uuid::from_u128(9)),
        name: "ci".to_string(),
        role_id: RoleId(ROLE),
        role_name: "reader".to_string(),
        created_by: ApiTokenCreator {
            id: CREATOR,
            name: "Creator".to_string(),
        },
        created_at: Utc::now(),
        expires_at: None,
        last_used_at: None,
    }
}

fn stored(expires_at: Option<DateTime<Utc>>, revoked_at: Option<DateTime<Utc>>) -> StoredApiToken {
    StoredApiToken {
        id: ApiTokenId(Uuid::from_u128(9)),
        organisation_id: OrganisationId(ORGANISATION),
        name: "ci".to_string(),
        role_id: RoleId(ROLE),
        created_by: UserId(CREATOR),
        expires_at,
        revoked_at,
    }
}

struct Row {
    new: NewApiToken,
    revoked_at: Option<DateTime<Utc>>,
}

#[derive(Default)]
struct MemoryTokens {
    rows: Mutex<Vec<Row>>,
}

impl MemoryTokens {
    fn with(count: usize) -> Self {
        let tokens = Self::default();
        for index in 0..count {
            tokens.rows.lock().unwrap().push(Row {
                new: NewApiToken {
                    id: ApiTokenId(Uuid::from_u128(1000 + index as u128)),
                    organisation_id: OrganisationId(ORGANISATION),
                    name: TokenName::parse(&format!("token-{index}")).unwrap(),
                    role_id: RoleId(ROLE),
                    created_by: UserId(CREATOR),
                    secret_hash: secret().hash(),
                    created_at: Utc::now(),
                    expires_at: None,
                },
                revoked_at: None,
            });
        }
        tokens
    }

    fn len(&self) -> usize {
        self.rows.lock().unwrap().len()
    }
}

impl ApiTokenRepository for &MemoryTokens {
    async fn lock_organisation(&self, _: OrganisationId) -> Result<(), CoreError> {
        Ok(())
    }

    async fn count_unrevoked(&self, organisation_id: OrganisationId) -> Result<usize, CoreError> {
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .filter(|row| row.new.organisation_id == organisation_id && row.revoked_at.is_none())
            .count())
    }

    async fn name_in_use(
        &self,
        organisation_id: OrganisationId,
        name: &str,
    ) -> Result<bool, CoreError> {
        Ok(self.rows.lock().unwrap().iter().any(|row| {
            row.new.organisation_id == organisation_id
                && row.revoked_at.is_none()
                && row.new.name.as_str() == name
        }))
    }

    async fn insert(&self, token: &NewApiToken) -> Result<(), CoreError> {
        self.rows.lock().unwrap().push(Row {
            new: token.clone(),
            revoked_at: None,
        });
        Ok(())
    }

    async fn list(&self, organisation_id: OrganisationId) -> Result<Vec<ApiTokenView>, CoreError> {
        let mut views: Vec<ApiTokenView> = self
            .rows
            .lock()
            .unwrap()
            .iter()
            .filter(|row| row.new.organisation_id == organisation_id && row.revoked_at.is_none())
            .map(|row| as_view(&row.new))
            .collect();
        views.reverse();
        Ok(views)
    }

    async fn find_view(
        &self,
        organisation_id: OrganisationId,
        id: ApiTokenId,
    ) -> Result<Option<ApiTokenView>, CoreError> {
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .find(|row| {
                row.new.organisation_id == organisation_id
                    && row.new.id == id
                    && row.revoked_at.is_none()
            })
            .map(|row| as_view(&row.new)))
    }

    async fn revoke(
        &self,
        organisation_id: OrganisationId,
        id: ApiTokenId,
        now: DateTime<Utc>,
    ) -> Result<bool, CoreError> {
        let mut rows = self.rows.lock().unwrap();
        match rows.iter_mut().find(|row| {
            row.new.organisation_id == organisation_id
                && row.new.id == id
                && row.revoked_at.is_none()
        }) {
            Some(row) => {
                row.revoked_at = Some(now);
                Ok(true)
            }
            None => Ok(false),
        }
    }

    async fn find_by_hash(&self, hash: &SecretHash) -> Result<Option<StoredApiToken>, CoreError> {
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .find(|row| row.new.secret_hash == *hash)
            .map(|row| StoredApiToken {
                id: row.new.id,
                organisation_id: row.new.organisation_id,
                name: row.new.name.as_str().to_string(),
                role_id: row.new.role_id,
                created_by: row.new.created_by,
                expires_at: row.new.expires_at,
                revoked_at: row.revoked_at,
            }))
    }

    async fn touch(&self, _: ApiTokenId, _: DateTime<Utc>) -> Result<bool, CoreError> {
        Ok(true)
    }
}

fn as_view(new: &NewApiToken) -> ApiTokenView {
    ApiTokenView {
        id: new.id,
        name: new.name.as_str().to_string(),
        role_id: new.role_id,
        role_name: "reader".to_string(),
        created_by: ApiTokenCreator {
            id: new.created_by.0,
            name: "Creator".to_string(),
        },
        created_at: new.created_at,
        expires_at: new.expires_at,
        last_used_at: None,
    }
}

struct StubRoles(Vec<Role>);

impl RoleRepository for StubRoles {
    async fn insert(&self, _: Role) -> Result<(), CoreError> {
        unreachable!()
    }

    async fn get_by_id(&self, role_id: RoleId) -> Result<Option<Role>, CoreError> {
        Ok(self.0.iter().find(|role| role.id == role_id).cloned())
    }

    async fn list_by_organisation(&self, _: OrganisationId) -> Result<Vec<Role>, CoreError> {
        unreachable!()
    }

    async fn list_by_names(
        &self,
        _: OrganisationId,
        _: Vec<String>,
    ) -> Result<Vec<Role>, CoreError> {
        unreachable!()
    }

    async fn update(&self, _: Role) -> Result<(), CoreError> {
        unreachable!()
    }

    async fn delete(&self, _: OrganisationId, _: RoleId) -> Result<(), CoreError> {
        unreachable!()
    }
}

struct StubUsers;

impl UserRepository for StubUsers {
    async fn upsert_by_email(&self, _: &User) -> Result<User, CoreError> {
        unreachable!()
    }

    async fn find_by_sub(&self, sub: &str) -> Result<Option<User>, CoreError> {
        Ok((sub == CREATOR.to_string()).then(|| User {
            id: UserId(CREATOR),
            email: "creator@example.test".to_string(),
            name: "Creator".to_string(),
            sub: sub.to_string(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }))
    }

    async fn find_by_email(&self, _: &str) -> Result<Option<User>, CoreError> {
        unreachable!()
    }
}

struct Held(Permissions);

impl PermissionProvider for Held {
    async fn permissions_for_organisation(
        &self,
        _: Identity,
        _: OrganisationId,
    ) -> Result<Permissions, CoreError> {
        Ok(self.0)
    }
}

fn role(permissions: Permissions) -> Role {
    Role {
        id: RoleId(ROLE),
        name: "reader".to_string(),
        permissions: permissions.bits(),
        organisation_id: Some(OrganisationId(ORGANISATION)),
        color: None,
        created_at: Utc::now(),
    }
}

fn person() -> Identity {
    Identity::User(AuthUser {
        id: CREATOR.to_string(),
        username: "creator".to_string(),
        email: None,
        name: None,
        roles: Vec::new(),
        scopes: Vec::new(),
        act: None,
    })
}

fn a_token() -> Identity {
    Identity::ApiToken(ApiToken::new(
        Uuid::from_u128(9),
        ORGANISATION,
        ROLE,
        CREATOR,
        "ci".to_string(),
    ))
}

fn command(name: &str) -> CreateApiTokenCommand {
    CreateApiTokenCommand {
        name: name.to_string(),
        role_id: RoleId(ROLE),
        expires_in_days: Some(30),
    }
}

fn service(
    tokens: &MemoryTokens,
    role: Option<Role>,
    held: Permissions,
) -> ApiTokenServiceImpl<&MemoryTokens, StubRoles, StubUsers, Held> {
    ApiTokenServiceImpl::new(
        tokens,
        StubRoles(role.into_iter().collect()),
        StubUsers,
        Held(held),
    )
}

fn organisation() -> OrganisationId {
    OrganisationId(ORGANISATION)
}

#[tokio::test]
async fn creating_returns_the_secret_once_and_stores_only_its_hash() {
    let tokens = MemoryTokens::default();
    let service = service(
        &tokens,
        Some(role(Permissions::VIEW_INSTANCES)),
        Permissions::ADMINISTRATOR,
    );

    let created = service
        .create_api_token(person(), organisation(), command("  ci  "))
        .await
        .expect("created");

    assert!(created.secret.expose().starts_with("aut_"));
    assert_eq!(created.token.name, "ci");
    assert!(created.token.expires_at.is_some());
    let stored = tokens.rows.lock().unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].new.secret_hash, created.secret.hash());
    assert!(
        !format!("{:?}", stored[0].new).contains(created.secret.expose()),
        "the row holds no secret"
    );
}

#[tokio::test]
async fn a_creator_must_hold_every_permission_of_the_role() {
    let tokens = MemoryTokens::default();
    let wide = role(Permissions::VIEW_INSTANCES | Permissions::DELETE_INSTANCES);
    let service = service(
        &tokens,
        Some(wide),
        Permissions::MANAGE_MEMBERS | Permissions::VIEW_INSTANCES,
    );

    let refused = service
        .create_api_token(person(), organisation(), command("ci"))
        .await;

    assert!(matches!(refused, Err(CoreError::PermissionDenied { .. })));
    assert_eq!(tokens.len(), 0);
}

#[tokio::test]
async fn an_administrator_role_needs_an_administrator_creator() {
    let tokens = MemoryTokens::default();
    let service = service(
        &tokens,
        Some(role(Permissions::ADMINISTRATOR)),
        Permissions::all() & !Permissions::ADMINISTRATOR,
    );

    let refused = service
        .create_api_token(person(), organisation(), command("ci"))
        .await;

    assert!(matches!(refused, Err(CoreError::PermissionDenied { .. })));
}

#[tokio::test]
async fn an_unknown_role_or_one_of_another_organisation_is_a_bad_request() {
    let tokens = MemoryTokens::default();
    let mut foreign = role(Permissions::VIEW_INSTANCES);
    foreign.organisation_id = Some(OrganisationId(Uuid::from_u128(99)));
    let mut global = role(Permissions::VIEW_INSTANCES);
    global.organisation_id = None;

    for candidate in [None, Some(foreign), Some(global)] {
        let refused = service(&tokens, candidate, Permissions::ADMINISTRATOR)
            .create_api_token(person(), organisation(), command("ci"))
            .await;

        assert!(matches!(
            refused,
            Err(CoreError::RoleNotInOrganisation { .. })
        ));
    }
    assert_eq!(tokens.len(), 0);
}

#[tokio::test]
async fn creating_and_revoking_need_to_manage_members_and_listing_to_view_them() {
    let tokens = MemoryTokens::with(1);
    let reader = service(
        &tokens,
        Some(role(Permissions::VIEW_INSTANCES)),
        Permissions::VIEW_MEMBERS,
    );

    assert!(
        reader
            .list_api_tokens(person(), organisation())
            .await
            .is_ok()
    );
    assert!(matches!(
        reader
            .create_api_token(person(), organisation(), command("ci"))
            .await,
        Err(CoreError::PermissionDenied { .. })
    ));
    assert!(matches!(
        reader
            .revoke_api_token(person(), organisation(), ApiTokenId(Uuid::from_u128(1000)))
            .await,
        Err(CoreError::PermissionDenied { .. })
    ));

    let nobody = service(&tokens, None, Permissions::MANAGE_MEMBERS);
    assert!(matches!(
        nobody.list_api_tokens(person(), organisation()).await,
        Err(CoreError::PermissionDenied { .. })
    ));
}

#[tokio::test]
async fn a_token_caller_is_refused_on_every_token_route() {
    let tokens = MemoryTokens::with(1);
    let service = service(
        &tokens,
        Some(role(Permissions::VIEW_INSTANCES)),
        Permissions::ADMINISTRATOR,
    );

    assert!(matches!(
        service.list_api_tokens(a_token(), organisation()).await,
        Err(CoreError::PermissionDenied { .. })
    ));
    assert!(matches!(
        service
            .create_api_token(a_token(), organisation(), command("ci"))
            .await,
        Err(CoreError::PermissionDenied { .. })
    ));
    assert!(matches!(
        service
            .revoke_api_token(a_token(), organisation(), ApiTokenId(Uuid::from_u128(1000)))
            .await,
        Err(CoreError::PermissionDenied { .. })
    ));
    assert!(refuse_api_token(&a_token()).is_err());
    assert!(refuse_api_token(&person()).is_ok());
}

#[tokio::test]
async fn a_26th_active_token_is_refused_but_a_revoked_one_frees_a_slot() {
    let tokens = MemoryTokens::with(MAX_ACTIVE_TOKENS);
    let service = service(
        &tokens,
        Some(role(Permissions::VIEW_INSTANCES)),
        Permissions::ADMINISTRATOR,
    );

    let refused = service
        .create_api_token(person(), organisation(), command("one-more"))
        .await;
    assert!(matches!(
        refused,
        Err(CoreError::ApiToken(ApiTokenError::TokenLimit))
    ));

    service
        .revoke_api_token(person(), organisation(), ApiTokenId(Uuid::from_u128(1000)))
        .await
        .expect("revoked");

    assert!(
        service
            .create_api_token(person(), organisation(), command("one-more"))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn a_duplicate_active_name_is_a_conflict_until_the_first_is_revoked() {
    let tokens = MemoryTokens::default();
    let service = service(
        &tokens,
        Some(role(Permissions::VIEW_INSTANCES)),
        Permissions::ADMINISTRATOR,
    );
    let first = service
        .create_api_token(person(), organisation(), command("ci"))
        .await
        .expect("created");

    let duplicate = service
        .create_api_token(person(), organisation(), command(" ci "))
        .await;
    assert!(matches!(
        duplicate,
        Err(CoreError::ApiToken(ApiTokenError::NameTaken { .. }))
    ));

    service
        .revoke_api_token(person(), organisation(), first.token.id)
        .await
        .expect("revoked");

    assert!(
        service
            .create_api_token(person(), organisation(), command("ci"))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn validation_errors_are_refused_before_anything_is_stored() {
    let tokens = MemoryTokens::default();
    let service = service(
        &tokens,
        Some(role(Permissions::VIEW_INSTANCES)),
        Permissions::ADMINISTRATOR,
    );

    for name in ["", "   ", "a\nb"] {
        let refused = service
            .create_api_token(person(), organisation(), command(name))
            .await;
        assert!(matches!(
            refused,
            Err(CoreError::ApiToken(ApiTokenError::Invalid { .. }))
        ));
    }
    let mut bad_days = command("ci");
    bad_days.expires_in_days = Some(7);
    assert!(matches!(
        service
            .create_api_token(person(), organisation(), bad_days)
            .await,
        Err(CoreError::ApiToken(ApiTokenError::Invalid { .. }))
    ));
    assert_eq!(tokens.len(), 0);
}

#[tokio::test]
async fn revoking_a_token_twice_or_one_of_another_organisation_is_not_found() {
    let tokens = MemoryTokens::with(1);
    let service = service(
        &tokens,
        Some(role(Permissions::VIEW_INSTANCES)),
        Permissions::ADMINISTRATOR,
    );
    let id = ApiTokenId(Uuid::from_u128(1000));

    assert!(
        service
            .revoke_api_token(person(), OrganisationId(Uuid::from_u128(5)), id)
            .await
            .is_err()
    );
    service
        .revoke_api_token(person(), organisation(), id)
        .await
        .expect("revoked");
    assert!(matches!(
        service.revoke_api_token(person(), organisation(), id).await,
        Err(CoreError::ApiToken(ApiTokenError::NotFound { .. }))
    ));
}

#[tokio::test]
async fn listing_excludes_revoked_tokens_and_puts_the_newest_first() {
    let tokens = MemoryTokens::with(3);
    let service = service(&tokens, None, Permissions::ADMINISTRATOR);
    service
        .revoke_api_token(person(), organisation(), ApiTokenId(Uuid::from_u128(1001)))
        .await
        .expect("revoked");

    let listed = service
        .list_api_tokens(person(), organisation())
        .await
        .expect("listed");

    assert_eq!(
        listed.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
        ["token-2", "token-0"]
    );
}

async fn created(tokens: &MemoryTokens, days: Option<i64>) -> CreatedApiToken {
    let mut command = command("ci");
    command.expires_in_days = days;
    service(
        tokens,
        Some(role(Permissions::VIEW_INSTANCES)),
        Permissions::ADMINISTRATOR,
    )
    .create_api_token(person(), organisation(), command)
    .await
    .expect("created")
}

#[tokio::test]
async fn a_created_secret_authenticates_as_a_token_identity() {
    let tokens = MemoryTokens::default();
    let created = created(&tokens, None).await;

    let identity = ApiTokenAuthentication::new(&tokens)
        .authenticate_api_token(created.secret.expose())
        .await
        .expect("authenticated");

    let Identity::ApiToken(token) = identity else {
        panic!("not a token identity");
    };
    assert_eq!(token.id, created.token.id.0);
    assert_eq!(token.organisation_id, ORGANISATION);
    assert_eq!(token.role_id, ROLE);
    assert_eq!(token.creator_user_id, CREATOR);
    assert_eq!(token.name, "ci");
}

#[tokio::test]
async fn unknown_malformed_revoked_and_expired_secrets_do_not_authenticate() {
    let tokens = MemoryTokens::default();
    let live = created(&tokens, None).await;
    let revoked = {
        let mut command = command("revoked");
        command.expires_in_days = None;
        let made = service(
            &tokens,
            Some(role(Permissions::VIEW_INSTANCES)),
            Permissions::ADMINISTRATOR,
        )
        .create_api_token(person(), organisation(), command)
        .await
        .expect("created");
        service(&tokens, None, Permissions::ADMINISTRATOR)
            .revoke_api_token(person(), organisation(), made.token.id)
            .await
            .expect("revoked");
        made
    };
    let expired = secret();
    tokens.rows.lock().unwrap().push(Row {
        new: NewApiToken {
            id: ApiTokenId(Uuid::from_u128(500)),
            organisation_id: organisation(),
            name: TokenName::parse("old").unwrap(),
            role_id: RoleId(ROLE),
            created_by: UserId(CREATOR),
            secret_hash: expired.hash(),
            created_at: Utc::now() - Duration::days(40),
            expires_at: Some(Utc::now() - Duration::days(10)),
        },
        revoked_at: None,
    });
    let authentication = ApiTokenAuthentication::new(&tokens);

    assert!(
        authentication
            .authenticate_api_token(live.secret.expose())
            .await
            .is_ok()
    );
    for refused in [
        revoked.secret.expose(),
        expired.expose(),
        secret().expose(),
        "aut_",
        "aut_not-a-real-token",
        "",
    ] {
        assert!(
            matches!(
                authentication.authenticate_api_token(refused).await,
                Err(CoreError::InvalidIdentity)
            ),
            "{refused}"
        );
    }
}
