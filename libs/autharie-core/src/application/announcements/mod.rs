use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    announcements::{
        AnnouncementId, AnnouncementPage, ReportedAnnouncement, UnreadAnnouncements,
        commands::{
            CreateAnnouncementCommand, ListAnnouncementsCommand, UpdateAnnouncementCommand,
        },
        ports::AnnouncementService,
        service::AnnouncementServiceImpl,
    },
};
use autharie_macros::transactional;
use chrono::{DateTime, Utc};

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
    async fn unread_announcements(
        &self,
        identity: Identity,
    ) -> Result<UnreadAnnouncements, CoreError> {
        AnnouncementServiceImpl::new(
            announcement_repository,
            PlatformRightsPolicy::new(),
            user_repository,
            fleet_audit_repository,
        )
        .unread_announcements(identity)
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
    async fn mark_announcement_seen(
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
        .mark_announcement_seen(identity, id)
        .await
    }

    #[transactional(announcement, user, fleet_audit)]
    async fn record_announcement_click(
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
        .record_announcement_click(identity, id)
        .await
    }

    #[transactional(announcement, user, fleet_audit)]
    async fn list_all_announcements(
        &self,
        identity: Identity,
        command: ListAnnouncementsCommand,
    ) -> Result<AnnouncementPage<ReportedAnnouncement>, CoreError> {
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
    ) -> Result<ReportedAnnouncement, CoreError> {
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
    ) -> Result<ReportedAnnouncement, CoreError> {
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
        at: Option<DateTime<Utc>>,
    ) -> Result<ReportedAnnouncement, CoreError> {
        AnnouncementServiceImpl::new(
            announcement_repository,
            PlatformRightsPolicy::new(),
            user_repository,
            fleet_audit_repository,
        )
        .publish_announcement(identity, id, at)
        .await
    }

    #[transactional(announcement, user, fleet_audit)]
    async fn unpublish_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> Result<ReportedAnnouncement, CoreError> {
        AnnouncementServiceImpl::new(
            announcement_repository,
            PlatformRightsPolicy::new(),
            user_repository,
            fleet_audit_repository,
        )
        .unpublish_announcement(identity, id)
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
