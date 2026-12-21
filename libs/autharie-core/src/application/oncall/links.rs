use autharie_auth::Identity;
use autharie_domain::oncall::links::{
    ChatActingResolver, ChatLinkServiceImpl, ChatSystem, ChatUserId, LinkCode, OperatorSubject,
};
use autharie_macros::transactional;
use chrono::{DateTime, Utc};

use crate::{AutharieService, CoreError, infrastructure::platform_realm::OperatorDirectoryAdapter};

impl AutharieService {
    #[transactional(chat_link)]
    pub async fn start_chat_link(
        &self,
        identity: &Identity,
        chat_user: &ChatUserId,
        now: DateTime<Utc>,
    ) -> Result<(LinkCode, DateTime<Utc>), CoreError> {
        ChatLinkServiceImpl::new(chat_link_repository)
            .start_link(identity, chat_user, now)
            .await
    }

    #[transactional(chat_link)]
    pub async fn confirm_chat_link(
        &self,
        identity: &Identity,
        code: &LinkCode,
        now: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        ChatLinkServiceImpl::new(chat_link_repository)
            .confirm_link(identity, code, now)
            .await
    }

    #[transactional(chat_link)]
    pub async fn unlink_chat_user(
        &self,
        identity: &Identity,
        system: ChatSystem,
        chat_user: &ChatUserId,
    ) -> Result<(), CoreError> {
        ChatLinkServiceImpl::new(chat_link_repository)
            .unlink(identity, system, chat_user)
            .await
    }

    #[transactional(chat_link)]
    async fn resolve_chat_acting(
        &self,
        system: ChatSystem,
        chat_user: &ChatUserId,
    ) -> Result<OperatorSubject, CoreError> {
        let directory =
            OperatorDirectoryAdapter::from_admin(self.realm.clone(), self.operator_roles.clone());
        ChatLinkServiceImpl::new(chat_link_repository)
            .resolve_acting(&directory, system, chat_user)
            .await
    }
}

impl ChatActingResolver for AutharieService {
    async fn resolve_acting(
        &self,
        system: ChatSystem,
        chat_user: &ChatUserId,
    ) -> Result<OperatorSubject, CoreError> {
        self.resolve_chat_acting(system, chat_user).await
    }
}
