use std::future::Future;

use autharie_auth::Identity;
use chrono::{DateTime, Utc};

use super::{
    ApiTokenId, ApiTokenView, CreateApiTokenCommand, CreatedApiToken, NewApiToken, SecretHash,
    StoredApiToken,
};
use crate::{CoreError, organisation::OrganisationId};

pub trait ApiTokenRepository: Send + Sync {
    fn lock_organisation(
        &self,
        organisation_id: OrganisationId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn count_unrevoked(
        &self,
        organisation_id: OrganisationId,
    ) -> impl Future<Output = Result<usize, CoreError>> + Send;

    fn name_in_use(
        &self,
        organisation_id: OrganisationId,
        name: &str,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn insert(&self, token: &NewApiToken) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn list(
        &self,
        organisation_id: OrganisationId,
    ) -> impl Future<Output = Result<Vec<ApiTokenView>, CoreError>> + Send;

    fn find_view(
        &self,
        organisation_id: OrganisationId,
        id: ApiTokenId,
    ) -> impl Future<Output = Result<Option<ApiTokenView>, CoreError>> + Send;

    fn revoke(
        &self,
        organisation_id: OrganisationId,
        id: ApiTokenId,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn find_by_hash(
        &self,
        hash: &SecretHash,
    ) -> impl Future<Output = Result<Option<StoredApiToken>, CoreError>> + Send;

    fn touch(
        &self,
        id: ApiTokenId,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;
}

pub trait ApiTokenService: Send + Sync {
    fn list_api_tokens(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> impl Future<Output = Result<Vec<ApiTokenView>, CoreError>> + Send;

    fn create_api_token(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        command: CreateApiTokenCommand,
    ) -> impl Future<Output = Result<CreatedApiToken, CoreError>> + Send;

    fn revoke_api_token(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        id: ApiTokenId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}

pub trait ApiTokenAuthenticator: Send + Sync {
    fn authenticate_api_token(
        &self,
        bearer: &str,
    ) -> impl Future<Output = Result<Identity, CoreError>> + Send;

    fn record_api_token_use(
        &self,
        id: ApiTokenId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}
