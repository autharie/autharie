use autharie_auth::{ApiToken, Identity};
use autharie_permission::Permissions;
use chrono::Utc;
use uuid::Uuid;

use super::{
    ApiTokenError, ApiTokenId, ApiTokenSecret, ApiTokenView, CreateApiTokenCommand,
    CreatedApiToken, Expiry, MAX_ACTIVE_TOKENS, NewApiToken, TokenName, creator_holds,
    ports::{ApiTokenAuthenticator, ApiTokenRepository, ApiTokenService},
};
use crate::{
    CoreError,
    organisation::OrganisationId,
    role::ports::{PermissionProvider, RoleRepository},
    user::ports::UserRepository,
};

pub fn refuse_api_token(identity: &Identity) -> Result<(), CoreError> {
    if identity.is_api_token() {
        return Err(CoreError::PermissionDenied {
            reason: "an API token cannot do this".to_string(),
        });
    }

    Ok(())
}

pub struct ApiTokenServiceImpl<A, R, U, P> {
    tokens: A,
    roles: R,
    users: U,
    permissions: P,
}

impl<A, R, U, P> ApiTokenServiceImpl<A, R, U, P> {
    pub fn new(tokens: A, roles: R, users: U, permissions: P) -> Self {
        Self {
            tokens,
            roles,
            users,
            permissions,
        }
    }
}

impl<A, R, U, P> ApiTokenServiceImpl<A, R, U, P>
where
    P: PermissionProvider,
{
    async fn held_by(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        needed: Permissions,
    ) -> Result<Permissions, CoreError> {
        refuse_api_token(&identity)?;

        let held = self
            .permissions
            .permissions_for_organisation(identity, organisation_id)
            .await?;

        if held.can(needed) {
            Ok(held)
        } else {
            Err(CoreError::PermissionDenied {
                reason: "insufficient permissions".to_string(),
            })
        }
    }
}

impl<A, R, U, P> ApiTokenService for ApiTokenServiceImpl<A, R, U, P>
where
    A: ApiTokenRepository,
    R: RoleRepository,
    U: UserRepository,
    P: PermissionProvider,
{
    async fn list_api_tokens(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<Vec<ApiTokenView>, CoreError> {
        self.held_by(identity, organisation_id, Permissions::VIEW_MEMBERS)
            .await?;

        self.tokens.list(organisation_id).await
    }

    async fn create_api_token(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        command: CreateApiTokenCommand,
    ) -> Result<CreatedApiToken, CoreError> {
        let sub = identity.id().to_string();
        let creator = self
            .held_by(identity, organisation_id, Permissions::MANAGE_MEMBERS)
            .await?;

        let name = TokenName::parse(&command.name)?;
        let expiry = Expiry::from_days(command.expires_in_days)?;

        let role = self
            .roles
            .get_by_id(command.role_id)
            .await?
            .filter(|role| role.organisation_id == Some(organisation_id))
            .ok_or(CoreError::RoleNotInOrganisation {
                organisation: organisation_id.0,
                role: command.role_id.0,
            })?;

        if !creator_holds(creator, Permissions::from_bits_truncate(role.permissions)) {
            return Err(CoreError::PermissionDenied {
                reason: "you cannot hand out a permission you do not hold".to_string(),
            });
        }

        let creator_user = self
            .users
            .find_by_sub(&sub)
            .await?
            .ok_or(CoreError::InvalidIdentity)?;

        self.tokens.lock_organisation(organisation_id).await?;

        if self.tokens.count_unrevoked(organisation_id).await? >= MAX_ACTIVE_TOKENS {
            return Err(ApiTokenError::TokenLimit.into());
        }
        if self
            .tokens
            .name_in_use(organisation_id, name.as_str())
            .await?
        {
            return Err(ApiTokenError::NameTaken {
                name: name.as_str().to_string(),
            }
            .into());
        }

        let secret = ApiTokenSecret::generate()?;
        let now = Utc::now();
        let id = ApiTokenId(Uuid::new_v4());

        self.tokens
            .insert(&NewApiToken {
                id,
                organisation_id,
                name,
                role_id: role.id,
                created_by: creator_user.id,
                secret_hash: secret.hash(),
                created_at: now,
                expires_at: expiry.expires_at(now),
            })
            .await?;

        let token = self
            .tokens
            .find_view(organisation_id, id)
            .await?
            .ok_or_else(|| {
                CoreError::InternalError("the API token vanished after it was created".to_string())
            })?;

        Ok(CreatedApiToken { token, secret })
    }

    async fn revoke_api_token(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        id: ApiTokenId,
    ) -> Result<(), CoreError> {
        self.held_by(identity, organisation_id, Permissions::MANAGE_MEMBERS)
            .await?;

        if self.tokens.revoke(organisation_id, id, Utc::now()).await? {
            Ok(())
        } else {
            Err(ApiTokenError::NotFound { id: id.0 }.into())
        }
    }
}

pub struct ApiTokenAuthentication<A> {
    tokens: A,
}

impl<A> ApiTokenAuthentication<A> {
    pub fn new(tokens: A) -> Self {
        Self { tokens }
    }
}

impl<A> ApiTokenAuthenticator for ApiTokenAuthentication<A>
where
    A: ApiTokenRepository,
{
    async fn authenticate_api_token(&self, bearer: &str) -> Result<Identity, CoreError> {
        let secret = ApiTokenSecret::parse(bearer).ok_or(CoreError::InvalidIdentity)?;

        let stored = self
            .tokens
            .find_by_hash(&secret.hash())
            .await?
            .filter(|stored| stored.is_usable_at(Utc::now()))
            .ok_or(CoreError::InvalidIdentity)?;

        Ok(Identity::ApiToken(ApiToken::new(
            stored.id.0,
            stored.organisation_id.0,
            stored.role_id.0,
            stored.created_by.0,
            stored.name,
        )))
    }

    async fn record_api_token_use(&self, id: ApiTokenId) -> Result<(), CoreError> {
        self.tokens.touch(id, Utc::now()).await.map(|_| ())
    }
}
