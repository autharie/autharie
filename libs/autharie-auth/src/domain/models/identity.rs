use serde::{Deserialize, Serialize};

use crate::domain::models::{
    api_token::ApiToken,
    claims::{Actor, Claims},
    client::Client,
    user::User,
};

/// Realm role that marks an identity as operating this installation.
pub const OPERATOR_ROLE: &str = "autharie-operator";

/// Realm role of the on-call bot's service account. It carries no operator
/// right: the bot reaches only the routes listed for it.
pub const ONCALL_BOT_ROLE: &str = "autharie-oncall-bot";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum Identity {
    User(User),
    Client(Client),
    ApiToken(ApiToken),
}

impl Identity {
    pub fn id(&self) -> &str {
        match self {
            Identity::User(u) => &u.id,
            Identity::Client(c) => &c.id,
            Identity::ApiToken(t) => t.subject(),
        }
    }

    pub fn is_user(&self) -> bool {
        matches!(self, Identity::User(_))
    }

    pub fn is_client(&self) -> bool {
        matches!(self, Identity::Client(_))
    }

    pub fn is_api_token(&self) -> bool {
        matches!(self, Identity::ApiToken(_))
    }

    /// Whether this identity operates the installation, as opposed to using it.
    ///
    /// Installation-wide rather than organisation-scoped: the permissions in
    /// `autharie-permission` say what a member may do inside their organisation,
    /// which is a different question from whether someone may see the
    /// infrastructure every organisation runs on.
    pub fn is_operator(&self) -> bool {
        match self {
            Identity::User(_) | Identity::Client(_) => {
                self.roles().iter().any(|role| role == OPERATOR_ROLE)
            }
            Identity::ApiToken(_) => false,
        }
    }

    pub fn is_oncall_bot(&self) -> bool {
        matches!(self, Identity::Client(c) if c.roles.iter().any(|role| role == ONCALL_BOT_ROLE))
    }

    pub fn username(&self) -> &str {
        match self {
            Identity::User(u) => &u.username,
            Identity::Client(c) => &c.client_id,
            Identity::ApiToken(t) => &t.name,
        }
    }

    pub fn roles(&self) -> &[String] {
        match self {
            Identity::User(u) => &u.roles,
            Identity::Client(c) => &c.roles,
            Identity::ApiToken(_) => &[],
        }
    }

    pub fn scopes(&self) -> &[String] {
        match self {
            Identity::User(u) => &u.scopes,
            Identity::Client(c) => &c.scopes,
            Identity::ApiToken(_) => &[],
        }
    }

    pub fn actor(&self) -> Option<&Actor> {
        match self {
            Identity::User(u) => u.act.as_ref(),
            Identity::Client(c) => c.act.as_ref(),
            Identity::ApiToken(_) => None,
        }
    }

    pub fn is_delegated(&self) -> bool {
        self.actor().is_some()
    }

    pub fn has_role(&self, role: &str) -> bool {
        self.roles().iter().any(|r| r == role)
    }
}

impl From<Claims> for Identity {
    fn from(claims: Claims) -> Self {
        let roles = claims.realm_roles().to_vec();
        let scopes = claims.scopes();
        let act = claims.act;

        if let Some(client_id) = claims.client_id {
            Identity::Client(Client {
                id: claims.sub.0,
                client_id,
                roles,
                scopes,
                act,
            })
        } else {
            Identity::User(User {
                id: claims.sub.0.clone(),
                email: claims.email,
                name: claims.name,
                roles,
                scopes,
                act,
                username: claims.preferred_username.unwrap_or(claims.sub.0),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use uuid::Uuid;

    use crate::domain::models::{
        api_token::ApiToken,
        identity::{ONCALL_BOT_ROLE, OPERATOR_ROLE},
    };

    /// Roles used to be dropped on the floor here: the field existed and was
    /// always empty, so any role check would have silently refused everyone.
    #[test]
    fn realm_roles_reach_the_identity() {
        let claims: Claims = serde_json::from_value(json!({
            "sub": "01234567-89ab-cdef-0123-456789abcdef",
            "iss": "https://id.example/realms/autharie",
            "scope": "openid",
            "preferred_username": "nathael",
            "realm_access": { "roles": ["autharie-operator", "default-roles-autharie"] }
        }))
        .expect("claims parse");

        let identity = Identity::from(claims);

        assert!(identity.roles().contains(&"autharie-operator".to_string()));
        assert!(identity.is_operator());
    }

    #[test]
    fn an_identity_without_the_role_is_not_an_operator() {
        let claims: Claims = serde_json::from_value(json!({
            "sub": "01234567-89ab-cdef-0123-456789abcdef",
            "iss": "https://id.example/realms/autharie",
            "scope": "openid",
            "preferred_username": "customer",
            "realm_access": { "roles": ["default-roles-autharie"] }
        }))
        .expect("claims parse");

        assert!(!Identity::from(claims).is_operator());
    }

    /// A token from an identity provider that sends no `realm_access` at all
    /// must parse rather than fail closed on deserialisation.
    #[test]
    fn a_token_without_realm_access_still_parses() {
        let claims: Claims = serde_json::from_value(json!({
            "sub": "01234567-89ab-cdef-0123-456789abcdef",
            "iss": "https://id.example/realms/autharie",
            "scope": "openid",
            "preferred_username": "customer"
        }))
        .expect("claims parse");

        assert!(claims.realm_roles().is_empty());
        assert!(!Identity::from(claims).is_operator());
    }

    use crate::domain::models::{
        claims::{Audience, Claims, RealmAccess},
        identity::Identity,
    };

    fn create_user_claims() -> Claims {
        Claims {
            sub: crate::domain::models::claims::Subject("user-123".to_string()),
            iss: "https://auth.ferriscord.com".to_string(),
            aud: Some(Audience::Single("ferriscord-api".to_string())),
            email: Some("john.doe@example.com".to_string()),
            email_verified: Some(true),
            exp: None,
            name: Some("John Doe".to_string()),
            preferred_username: Some("johndoe".to_string()),
            given_name: Some("John".to_string()),
            family_name: Some("Doe".to_string()),
            scope: "openid profile email".to_string(),
            client_id: None,
            realm_access: Some(RealmAccess {
                roles: ["user", "moderator"]
                    .iter()
                    .map(|r: &&str| r.to_string())
                    .collect(),
            }),
            act: None,
            extra: serde_json::Map::new(),
        }
    }

    fn create_service_account_claims() -> Claims {
        Claims {
            sub: crate::domain::models::claims::Subject("service-123".to_string()),
            iss: "https://auth.ferriscord.com".to_string(),
            aud: Some(Audience::Single("ferriscord-api".to_string())),
            email: None,
            email_verified: Some(false),
            name: None,
            exp: None,
            preferred_username: Some("service-account-bot".to_string()),
            given_name: None,
            family_name: None,
            scope: "admin:all read:users write:messages".to_string(),
            client_id: Some("ferriscord-bot".to_string()),
            realm_access: Some(RealmAccess {
                roles: ["service", "bot"]
                    .iter()
                    .map(|r: &&str| r.to_string())
                    .collect(),
            }),
            act: None,
            extra: serde_json::Map::new(),
        }
    }

    #[test]
    fn the_scope_claim_is_parsed_into_the_identity() {
        let user = Identity::from(create_user_claims());
        let client = Identity::from(create_service_account_claims());

        assert_eq!(user.scopes(), ["openid", "profile", "email"]);
        assert_eq!(
            client.scopes(),
            ["admin:all", "read:users", "write:messages"]
        );
    }

    #[test]
    fn an_act_claim_makes_the_identity_delegated() {
        let mut claims = create_user_claims();
        assert!(!Identity::from(claims.clone()).is_delegated());

        claims.act = Some(crate::domain::models::claims::Actor::default());
        assert!(Identity::from(claims).is_delegated());

        let mut client = create_service_account_claims();
        client.act = Some(crate::domain::models::claims::Actor::default());
        assert!(Identity::from(client).is_delegated());
    }

    #[test]
    fn an_empty_scope_claim_yields_no_scopes() {
        let mut claims = create_user_claims();
        claims.scope = "  ".to_string();

        assert!(Identity::from(claims).scopes().is_empty());
    }

    #[test]
    fn test_claims_to_identity_user() {
        let claims = create_user_claims();
        let identity: Identity = claims.into();

        match identity {
            Identity::User(user) => {
                assert_eq!(user.id, "user-123");
                assert_eq!(user.username, "johndoe");
                assert_eq!(user.email, Some("john.doe@example.com".to_string()));
                assert_eq!(user.name, Some("John Doe".to_string()));
            }
            Identity::Client(_) | Identity::ApiToken(_) => panic!("Expected User"),
        }
    }

    #[test]
    fn test_claims_to_identity_service_account() {
        let claims = create_service_account_claims();
        let identity: Identity = claims.into();

        match identity {
            Identity::Client(client) => {
                assert_eq!(client.id, "service-123");
                assert_eq!(client.client_id, "ferriscord-bot");
            }
            Identity::User(_) | Identity::ApiToken(_) => panic!("Expected Client"),
        }
    }

    #[test]
    fn test_identity_accessors_for_user() {
        let claims = create_user_claims();
        let identity: Identity = claims.into();

        assert!(identity.is_user());
        assert!(!identity.is_client());
        assert_eq!(identity.id(), "user-123");
        assert_eq!(identity.username(), "johndoe");
        assert_eq!(identity.roles(), ["user", "moderator"]);
        assert!(!identity.has_role("admin"));
    }

    fn api_token() -> Identity {
        Identity::ApiToken(ApiToken::new(
            Uuid::from_u128(7),
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            Uuid::from_u128(3),
            "ci".to_string(),
        ))
    }

    #[test]
    fn an_api_token_has_its_own_namespaced_id() {
        let identity = api_token();

        assert_eq!(
            identity.id(),
            "api-token:00000000-0000-0000-0000-000000000007"
        );
        assert!(identity.is_api_token());
        assert!(!identity.is_user());
        assert!(!identity.is_client());
    }

    #[test]
    fn an_api_token_has_no_roles_scopes_actor_or_operator_standing() {
        let identity = api_token();

        assert!(identity.roles().is_empty());
        assert!(identity.scopes().is_empty());
        assert!(identity.actor().is_none());
        assert!(!identity.is_delegated());
        assert!(!identity.is_operator());
        assert!(!identity.has_role(OPERATOR_ROLE));
    }

    #[test]
    fn test_identity_accessors_for_client() {
        let claims = create_service_account_claims();
        let identity: Identity = claims.into();

        assert!(identity.is_client());
        assert!(!identity.is_user());
        assert_eq!(identity.id(), "service-123");
        assert_eq!(identity.username(), "ferriscord-bot");
        assert_eq!(identity.roles(), ["service", "bot"]);
        assert!(identity.has_role("service"));
    }

    #[test]
    fn a_client_with_the_bot_role_is_the_oncall_bot() {
        let mut claims = create_service_account_claims();
        claims.realm_access = Some(RealmAccess {
            roles: vec![ONCALL_BOT_ROLE.to_string()],
        });

        assert!(Identity::from(claims).is_oncall_bot());
    }

    #[test]
    fn a_user_with_the_bot_role_is_not_the_oncall_bot() {
        let mut claims = create_user_claims();
        claims.realm_access = Some(RealmAccess {
            roles: vec![ONCALL_BOT_ROLE.to_string()],
        });

        assert!(!Identity::from(claims).is_oncall_bot());
    }

    #[test]
    fn a_client_without_the_bot_role_and_an_api_token_are_not_the_oncall_bot() {
        assert!(!Identity::from(create_service_account_claims()).is_oncall_bot());
        assert!(!api_token().is_oncall_bot());
    }
}
