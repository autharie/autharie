use std::future::Future;

use autharie_auth::Identity;
use chrono::{DateTime, Utc};

use crate::{
    CoreError,
    announcements::{
        Announcement, AnnouncementCursor, AnnouncementId, AnnouncementPage,
        commands::{
            CreateAnnouncementCommand, ListAnnouncementsCommand, UpdateAnnouncementCommand,
        },
    },
    user::UserId,
};

pub trait AnnouncementRepository: Send + Sync {
    fn insert(
        &self,
        announcement: &Announcement,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn find(
        &self,
        id: AnnouncementId,
    ) -> impl Future<Output = Result<Option<Announcement>, CoreError>> + Send;

    fn update_content(
        &self,
        announcement: &Announcement,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn publish(
        &self,
        id: AnnouncementId,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn delete(&self, id: AnnouncementId) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn list_published(
        &self,
        cursor: Option<&AnnouncementCursor>,
        limit: usize,
    ) -> impl Future<Output = Result<AnnouncementPage, CoreError>> + Send;

    fn list_all(
        &self,
        cursor: Option<&AnnouncementCursor>,
        limit: usize,
    ) -> impl Future<Output = Result<AnnouncementPage, CoreError>> + Send;

    fn unread_count(&self, user: UserId) -> impl Future<Output = Result<u64, CoreError>> + Send;

    fn mark_seen(
        &self,
        user: UserId,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}

pub trait AnnouncementService: Send + Sync {
    fn list_published_announcements(
        &self,
        identity: Identity,
        command: ListAnnouncementsCommand,
    ) -> impl Future<Output = Result<AnnouncementPage, CoreError>> + Send;

    fn count_unread_announcements(
        &self,
        identity: Identity,
    ) -> impl Future<Output = Result<u64, CoreError>> + Send;

    fn mark_announcements_seen(
        &self,
        identity: Identity,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn list_all_announcements(
        &self,
        identity: Identity,
        command: ListAnnouncementsCommand,
    ) -> impl Future<Output = Result<AnnouncementPage, CoreError>> + Send;

    fn create_announcement(
        &self,
        identity: Identity,
        command: CreateAnnouncementCommand,
    ) -> impl Future<Output = Result<Announcement, CoreError>> + Send;

    fn update_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
        command: UpdateAnnouncementCommand,
    ) -> impl Future<Output = Result<Announcement, CoreError>> + Send;

    fn publish_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> impl Future<Output = Result<Announcement, CoreError>> + Send;

    fn delete_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}
