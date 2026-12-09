use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    api_tokens::{
        ApiTokenId, ApiTokenView, CreateApiTokenCommand, CreatedApiToken,
        ports::{ApiTokenAuthenticator, ApiTokenService},
        service::{ApiTokenAuthentication, ApiTokenServiceImpl},
    },
    organisation::OrganisationId,
};
use autharie_macros::transactional;

use crate::{AutharieService, infrastructure::role::permissions_in};

impl ApiTokenService for AutharieService {
    #[transactional(api_token, role, user)]
    async fn list_api_tokens(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<Vec<ApiTokenView>, CoreError> {
        ApiTokenServiceImpl::new(
            api_token_repository,
            role_repository,
            user_repository,
            permissions_in(&tx),
        )
        .list_api_tokens(identity, organisation_id)
        .await
    }

    #[transactional(api_token, role, user)]
    async fn create_api_token(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        command: CreateApiTokenCommand,
    ) -> Result<CreatedApiToken, CoreError> {
        ApiTokenServiceImpl::new(
            api_token_repository,
            role_repository,
            user_repository,
            permissions_in(&tx),
        )
        .create_api_token(identity, organisation_id, command)
        .await
    }

    #[transactional(api_token, role, user)]
    async fn revoke_api_token(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        id: ApiTokenId,
    ) -> Result<(), CoreError> {
        ApiTokenServiceImpl::new(
            api_token_repository,
            role_repository,
            user_repository,
            permissions_in(&tx),
        )
        .revoke_api_token(identity, organisation_id, id)
        .await
    }
}

impl ApiTokenAuthenticator for AutharieService {
    #[transactional(api_token)]
    async fn authenticate_api_token(&self, bearer: &str) -> Result<Identity, CoreError> {
        ApiTokenAuthentication::new(api_token_repository)
            .authenticate_api_token(bearer)
            .await
    }

    #[transactional(api_token)]
    async fn record_api_token_use(&self, id: ApiTokenId) -> Result<(), CoreError> {
        ApiTokenAuthentication::new(api_token_repository)
            .record_api_token_use(id)
            .await
    }
}

#[cfg(test)]
mod tests {
    use autharie_auth::User;
    use sqlx::postgres::PgPoolOptions;
    use uuid::Uuid;

    use super::*;

    fn unreachable_service() -> AutharieService {
        let pool = PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(50))
            .connect_lazy("postgres://user:pass@127.0.0.1:1/db")
            .expect("valid database url");

        AutharieService::new(pool)
    }

    fn identity() -> Identity {
        Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: "user".to_string(),
            username: "user".to_string(),
            email: None,
            name: None,
            roles: vec![],
        })
    }

    #[tokio::test]
    async fn every_call_maps_a_pool_error() {
        let service = unreachable_service();
        let organisation = OrganisationId(Uuid::nil());
        let unreachable = |result: Result<(), CoreError>| {
            assert!(matches!(result, Err(CoreError::DatabaseError { .. })));
        };

        unreachable(
            service
                .list_api_tokens(identity(), organisation)
                .await
                .map(|_| ()),
        );
        unreachable(
            service
                .create_api_token(
                    identity(),
                    organisation,
                    CreateApiTokenCommand {
                        name: "ci".to_string(),
                        role_id: autharie_domain::role::RoleId(Uuid::nil()),
                        expires_in_days: None,
                    },
                )
                .await
                .map(|_| ()),
        );
        unreachable(
            service
                .revoke_api_token(identity(), organisation, ApiTokenId(Uuid::nil()))
                .await,
        );
        unreachable(service.authenticate_api_token("aut_x").await.map(|_| ()));
        unreachable(service.record_api_token_use(ApiTokenId(Uuid::nil())).await);
    }
}
