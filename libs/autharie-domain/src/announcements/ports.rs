use std::future::Future;

use autharie_auth::Identity;
use chrono::{DateTime, Utc};

use crate::{
    CoreError,
    announcements::{
        Announcement, AnnouncementCursor, AnnouncementId, AnnouncementPage, AnnouncementStats,
        ImageBytes, ImageKey, ReportedAnnouncement, UnreadAnnouncements,
        commands::{
            CreateAnnouncementCommand, ListAnnouncementsCommand, UpdateAnnouncementCommand,
        },
    },
    organisation::OrganisationId,
    user::UserId,
};

pub trait AnnouncementRepository: Send + Sync {
    fn insert(
        &self,
        announcement: &Announcement,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn find_for_update(
        &self,
        id: AnnouncementId,
    ) -> impl Future<Output = Result<Option<Announcement>, CoreError>> + Send;

    fn update(
        &self,
        announcement: &Announcement,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn delete(&self, id: AnnouncementId) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn unknown_organisations(
        &self,
        ids: &[OrganisationId],
    ) -> impl Future<Output = Result<Vec<OrganisationId>, CoreError>> + Send;

    fn list_reaching(
        &self,
        user: UserId,
        now: DateTime<Utc>,
        cursor: Option<&AnnouncementCursor>,
        limit: usize,
    ) -> impl Future<Output = Result<AnnouncementPage, CoreError>> + Send;

    fn list_all(
        &self,
        cursor: Option<&AnnouncementCursor>,
        limit: usize,
    ) -> impl Future<Output = Result<AnnouncementPage<ReportedAnnouncement>, CoreError>> + Send;

    fn stats(
        &self,
        id: AnnouncementId,
    ) -> impl Future<Output = Result<AnnouncementStats, CoreError>> + Send;

    fn unread(
        &self,
        user: UserId,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<UnreadAnnouncements, CoreError>> + Send;

    fn record_reads(
        &self,
        user: UserId,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn record_read(
        &self,
        id: AnnouncementId,
        user: UserId,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn record_click(
        &self,
        id: AnnouncementId,
        user: UserId,
        now: DateTime<Utc>,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;
}

pub trait AnnouncementImageStore: Send + Sync {
    fn put(
        &self,
        key: &ImageKey,
        image: &ImageBytes,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn get(
        &self,
        key: &ImageKey,
    ) -> impl Future<Output = Result<Option<Vec<u8>>, CoreError>> + Send;

    fn delete(&self, key: &ImageKey) -> impl Future<Output = Result<(), CoreError>> + Send;
}

pub trait AnnouncementService: Send + Sync {
    fn list_published_announcements(
        &self,
        identity: Identity,
        command: ListAnnouncementsCommand,
    ) -> impl Future<Output = Result<AnnouncementPage, CoreError>> + Send;

    fn unread_announcements(
        &self,
        identity: Identity,
    ) -> impl Future<Output = Result<UnreadAnnouncements, CoreError>> + Send;

    fn mark_announcements_seen(
        &self,
        identity: Identity,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn mark_announcement_seen(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn record_announcement_click(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn list_all_announcements(
        &self,
        identity: Identity,
        command: ListAnnouncementsCommand,
    ) -> impl Future<Output = Result<AnnouncementPage<ReportedAnnouncement>, CoreError>> + Send;

    fn create_announcement(
        &self,
        identity: Identity,
        command: CreateAnnouncementCommand,
    ) -> impl Future<Output = Result<ReportedAnnouncement, CoreError>> + Send;

    fn update_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
        command: UpdateAnnouncementCommand,
    ) -> impl Future<Output = Result<ReportedAnnouncement, CoreError>> + Send;

    fn publish_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
        at: Option<DateTime<Utc>>,
    ) -> impl Future<Output = Result<ReportedAnnouncement, CoreError>> + Send;

    fn unpublish_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> impl Future<Output = Result<ReportedAnnouncement, CoreError>> + Send;

    fn delete_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn set_announcement_image(
        &self,
        identity: Identity,
        id: AnnouncementId,
        bytes: Vec<u8>,
    ) -> impl Future<Output = Result<ReportedAnnouncement, CoreError>> + Send;

    fn remove_announcement_image(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> impl Future<Output = Result<ReportedAnnouncement, CoreError>> + Send;

    fn announcement_image(
        &self,
        key: String,
    ) -> impl Future<Output = Result<ImageBytes, CoreError>> + Send;
}
