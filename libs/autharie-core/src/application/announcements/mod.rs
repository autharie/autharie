use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    announcements::{
        Announcement, AnnouncementId, AnnouncementPage,
        commands::{
            CreateAnnouncementCommand, ListAnnouncementsCommand, UpdateAnnouncementCommand,
        },
        ports::AnnouncementService,
        service::AnnouncementServiceImpl,
    },
};
use autharie_macros::transactional;

use crate::{AutharieService, policy::PlatformRightsPolicy};

impl AnnouncementService for AutharieService {
    #[transactional(announcement, user, fleet_audit)]
    async fn list_published_announcements(
        &self,
        identity: Identity,
        command: ListAnnouncementsCommand,
    ) -> Result<AnnouncementPage, CoreError> {
        AnnouncementServiceImpl::new(
            announcement_repository,
            PlatformRightsPolicy::new(),
            user_repository,
            fleet_audit_repository,
        )
        .list_published_announcements(identity, command)
        .await
    }

    #[transactional(announcement, user, fleet_audit)]
    async fn count_unread_announcements(&self, identity: Identity) -> Result<u64, CoreError> {
        AnnouncementServiceImpl::new(
            announcement_repository,
            PlatformRightsPolicy::new(),
            user_repository,
            fleet_audit_repository,
        )
        .count_unread_announcements(identity)
        .await
    }

    #[transactional(announcement, user, fleet_audit)]
    async fn mark_announcements_seen(&self, identity: Identity) -> Result<(), CoreError> {
        AnnouncementServiceImpl::new(
            announcement_repository,
            PlatformRightsPolicy::new(),
            user_repository,
            fleet_audit_repository,
        )
        .mark_announcements_seen(identity)
        .await
    }

    #[transactional(announcement, user, fleet_audit)]
    async fn list_all_announcements(
        &self,
        identity: Identity,
        command: ListAnnouncementsCommand,
    ) -> Result<AnnouncementPage, CoreError> {
        AnnouncementServiceImpl::new(
            announcement_repository,
            PlatformRightsPolicy::new(),
            user_repository,
            fleet_audit_repository,
        )
        .list_all_announcements(identity, command)
        .await
    }

    #[transactional(announcement, user, fleet_audit)]
    async fn create_announcement(
        &self,
        identity: Identity,
        command: CreateAnnouncementCommand,
    ) -> Result<Announcement, CoreError> {
        AnnouncementServiceImpl::new(
            announcement_repository,
            PlatformRightsPolicy::new(),
            user_repository,
            fleet_audit_repository,
        )
        .create_announcement(identity, command)
        .await
    }

    #[transactional(announcement, user, fleet_audit)]
    async fn update_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
        command: UpdateAnnouncementCommand,
    ) -> Result<Announcement, CoreError> {
        AnnouncementServiceImpl::new(
            announcement_repository,
            PlatformRightsPolicy::new(),
            user_repository,
            fleet_audit_repository,
        )
        .update_announcement(identity, id, command)
        .await
    }

    #[transactional(announcement, user, fleet_audit)]
    async fn publish_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> Result<Announcement, CoreError> {
        AnnouncementServiceImpl::new(
            announcement_repository,
            PlatformRightsPolicy::new(),
            user_repository,
            fleet_audit_repository,
        )
        .publish_announcement(identity, id)
        .await
    }

    #[transactional(announcement, user, fleet_audit)]
    async fn delete_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> Result<(), CoreError> {
        AnnouncementServiceImpl::new(
            announcement_repository,
            PlatformRightsPolicy::new(),
            user_repository,
            fleet_audit_repository,
        )
        .delete_announcement(identity, id)
        .await
    }
}
