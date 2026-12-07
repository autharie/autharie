use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    announcements::{
        AnnouncementId, AnnouncementPage, ImageBytes, ImageKey, ReplacedImage,
        ReportedAnnouncement, UnreadAnnouncements,
        commands::{
            CreateAnnouncementCommand, ListAnnouncementsCommand, UpdateAnnouncementCommand,
        },
        ports::AnnouncementService,
        service::{AnnouncementServiceImpl, discard_image, read_image},
    },
};
use autharie_macros::transactional;
use chrono::{DateTime, Utc};

use crate::{AutharieService, policy::PlatformRightsPolicy};

impl AutharieService {
    #[transactional(announcement, user, fleet_audit)]
    async fn replace_announcement_image(
        &self,
        identity: Identity,
        id: AnnouncementId,
        bytes: Option<Vec<u8>>,
    ) -> Result<ReplacedImage, CoreError> {
        AnnouncementServiceImpl::new(
            announcement_repository,
            PlatformRightsPolicy::new(),
            user_repository,
            fleet_audit_repository,
            self.announcement_images().clone(),
        )
        .replace_image(identity, id, bytes)
        .await
    }

    #[transactional(announcement, user, fleet_audit)]
    async fn delete_announcement_row(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> Result<Option<ImageKey>, CoreError> {
        AnnouncementServiceImpl::new(
            announcement_repository,
            PlatformRightsPolicy::new(),
            user_repository,
            fleet_audit_repository,
            self.announcement_images().clone(),
        )
        .delete(identity, id)
        .await
    }
}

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
            self.announcement_images().clone(),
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
            self.announcement_images().clone(),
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
            self.announcement_images().clone(),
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
            self.announcement_images().clone(),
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
            self.announcement_images().clone(),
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
            self.announcement_images().clone(),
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
            self.announcement_images().clone(),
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
            self.announcement_images().clone(),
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
            self.announcement_images().clone(),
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
            self.announcement_images().clone(),
        )
        .unpublish_announcement(identity, id)
        .await
    }

    async fn delete_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> Result<(), CoreError> {
        let image = self.delete_announcement_row(identity, id).await?;
        discard_image(self.announcement_images(), image).await;

        Ok(())
    }

    async fn set_announcement_image(
        &self,
        identity: Identity,
        id: AnnouncementId,
        bytes: Vec<u8>,
    ) -> Result<ReportedAnnouncement, CoreError> {
        let replaced = self
            .replace_announcement_image(identity, id, Some(bytes))
            .await?;
        discard_image(self.announcement_images(), replaced.discarded).await;

        Ok(replaced.announcement)
    }

    async fn remove_announcement_image(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> Result<ReportedAnnouncement, CoreError> {
        let replaced = self.replace_announcement_image(identity, id, None).await?;
        discard_image(self.announcement_images(), replaced.discarded).await;

        Ok(replaced.announcement)
    }

    async fn announcement_image(&self, key: String) -> Result<ImageBytes, CoreError> {
        read_image(self.announcement_images(), &key).await
    }
}
