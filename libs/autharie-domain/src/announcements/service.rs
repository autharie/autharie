use autharie_auth::Identity;
use chrono::{DateTime, Utc};
use serde_json::json;
use std::str::FromStr;

use crate::{
    CoreError,
    announcements::{
        Action, Announcement, AnnouncementError, AnnouncementId, AnnouncementPage,
        AnnouncementStats, AnnouncementTitle, Audience, ImageBytes, ImageKey, Points,
        ReplacedImage, ReportedAnnouncement, UnreadAnnouncements,
        commands::{
            AudienceInput, CreateAnnouncementCommand, ListAnnouncementsCommand,
            UpdateAnnouncementCommand,
        },
        ports::{AnnouncementImageStore, AnnouncementRepository, AnnouncementService},
    },
    audit::{
        AuditChange,
        fleet::{
            FleetAuditAction, FleetAuditEntry, FleetAuditEntryId, FleetTarget,
            ports::FleetAuditRepository, service::fleet_actor,
        },
    },
    generate_uuid_v7,
    platform::{PlatformRight, ports::PlatformPolicy},
    user::{UserId, ports::UserRepository},
};

pub async fn discard_image<I: AnnouncementImageStore>(images: &I, key: Option<ImageKey>) {
    let Some(key) = key else {
        return;
    };

    if let Err(error) = images.delete(&key).await {
        tracing::warn!(%key, %error, "an announcement image nothing points to stays in the store");
    }
}

pub async fn read_image<I: AnnouncementImageStore>(
    images: &I,
    key: &str,
) -> Result<ImageBytes, CoreError> {
    let key = ImageKey::from_str(key)?;
    let bytes = images
        .get(&key)
        .await?
        .ok_or(AnnouncementError::ImageNotFound)?;

    ImageBytes::try_from(bytes).map_err(|error| {
        CoreError::InternalError(format!(
            "stored announcement image {key} is invalid: {error}"
        ))
    })
}

pub struct AnnouncementServiceImpl<R, P, U, FA, I>
where
    R: AnnouncementRepository,
    P: PlatformPolicy,
    U: UserRepository,
    FA: FleetAuditRepository,
    I: AnnouncementImageStore,
{
    announcements: R,
    policy: P,
    users: U,
    fleet_audit: FA,
    images: I,
}

impl<R, P, U, FA, I> AnnouncementServiceImpl<R, P, U, FA, I>
where
    R: AnnouncementRepository,
    P: PlatformPolicy,
    U: UserRepository,
    FA: FleetAuditRepository,
    I: AnnouncementImageStore,
{
    pub fn new(announcements: R, policy: P, users: U, fleet_audit: FA, images: I) -> Self {
        Self {
            announcements,
            policy,
            users,
            fleet_audit,
            images,
        }
    }

    /// Changes the row and hands back the key it no longer points to. The
    /// caller deletes that object once the row is durable, with
    /// [`discard_image`]: deleted any earlier, a failed write would leave the
    /// announcement pointing at nothing.
    pub async fn replace_image(
        &self,
        identity: Identity,
        id: AnnouncementId,
        bytes: Option<Vec<u8>>,
    ) -> Result<ReplacedImage, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let image = bytes.map(ImageBytes::try_from).transpose()?;
        let mut announcement = self.existing(id).await?;
        let discarded = announcement.image.take();

        let Some(image) = image else {
            if discarded.is_none() {
                return Ok(ReplacedImage {
                    announcement: self.reported(announcement).await?,
                    discarded: None,
                });
            }

            return self
                .write_image(
                    &identity,
                    announcement,
                    FleetAuditAction::AnnouncementImageRemoved,
                    None,
                )
                .await
                .map(|announcement| ReplacedImage {
                    announcement,
                    discarded,
                });
        };

        let key = ImageKey::generate();
        self.images.put(&key, &image).await?;
        announcement.image = Some(key.clone());

        let change = AuditChange::new(
            json!({}),
            json!({
                "content_type": image.format().content_type(),
                "bytes": image.as_slice().len(),
            }),
        )?;
        let written = self
            .write_image(
                &identity,
                announcement,
                FleetAuditAction::AnnouncementImageSet,
                Some(change),
            )
            .await;

        match written {
            Ok(announcement) => Ok(ReplacedImage {
                announcement,
                discarded,
            }),
            Err(error) => {
                discard_image(&self.images, Some(key)).await;
                Err(error)
            }
        }
    }

    async fn write_image(
        &self,
        identity: &Identity,
        mut announcement: Announcement,
        action: FleetAuditAction,
        change: Option<AuditChange>,
    ) -> Result<ReportedAnnouncement, CoreError> {
        let now = Utc::now();
        announcement.updated_at = now;

        self.announcements.update(&announcement).await?;
        self.record(identity, action, announcement.id, change, now)
            .await?;

        self.reported(announcement).await
    }

    /// Deletes the row and hands back the key of its image, for the caller to
    /// [`discard_image`] once the deletion is durable.
    pub async fn delete(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> Result<Option<ImageKey>, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let announcement = self.existing(id).await?;
        self.announcements.delete(id).await?;
        self.record(
            &identity,
            FleetAuditAction::AnnouncementDeleted,
            id,
            None,
            Utc::now(),
        )
        .await?;

        Ok(announcement.image)
    }

    async fn caller(&self, identity: &Identity) -> Result<UserId, CoreError> {
        self.users
            .find_by_sub(identity.id())
            .await?
            .map(|user| user.id)
            .ok_or(CoreError::InvalidIdentity)
    }

    async fn existing(&self, id: AnnouncementId) -> Result<Announcement, CoreError> {
        self.announcements
            .find_for_update(id)
            .await?
            .ok_or_else(|| AnnouncementError::NotFound { id }.into())
    }

    async fn audience(&self, input: AudienceInput) -> Result<Audience, CoreError> {
        let audience = Audience::try_from(input)?;
        let unknown = self
            .announcements
            .unknown_organisations(audience.organisation_ids())
            .await?;

        match unknown.first() {
            Some(id) => Err(AnnouncementError::invalid(
                "audience.organisation_ids",
                format!("no organisation '{}'", id.0),
            )
            .into()),
            None => Ok(audience),
        }
    }

    async fn reported(
        &self,
        announcement: Announcement,
    ) -> Result<ReportedAnnouncement, CoreError> {
        Ok(ReportedAnnouncement {
            stats: self.announcements.stats(announcement.id).await?,
            announcement,
        })
    }

    async fn record(
        &self,
        identity: &Identity,
        action: FleetAuditAction,
        id: AnnouncementId,
        change: Option<AuditChange>,
        at: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        self.fleet_audit
            .append(FleetAuditEntry::record(
                FleetAuditEntryId(generate_uuid_v7()),
                fleet_actor(identity),
                action,
                FleetTarget::Announcement { id },
                change,
                at,
            ))
            .await
    }
}

impl<R, P, U, FA, I> AnnouncementService for AnnouncementServiceImpl<R, P, U, FA, I>
where
    R: AnnouncementRepository,
    P: PlatformPolicy,
    U: UserRepository,
    FA: FleetAuditRepository,
    I: AnnouncementImageStore,
{
    async fn list_published_announcements(
        &self,
        identity: Identity,
        command: ListAnnouncementsCommand,
    ) -> Result<AnnouncementPage, CoreError> {
        let user = self.caller(&identity).await?;

        self.announcements
            .list_reaching(user, Utc::now(), command.cursor.as_ref(), command.limit)
            .await
    }

    async fn unread_announcements(
        &self,
        identity: Identity,
    ) -> Result<UnreadAnnouncements, CoreError> {
        let user = self.caller(&identity).await?;

        self.announcements.unread(user, Utc::now()).await
    }

    async fn mark_announcements_seen(&self, identity: Identity) -> Result<(), CoreError> {
        let user = self.caller(&identity).await?;

        self.announcements.record_reads(user, Utc::now()).await
    }

    async fn mark_announcement_seen(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> Result<(), CoreError> {
        let user = self.caller(&identity).await?;

        if !self.announcements.record_read(id, user, Utc::now()).await? {
            return Err(AnnouncementError::NotFound { id }.into());
        }

        Ok(())
    }

    async fn record_announcement_click(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> Result<(), CoreError> {
        let user = self.caller(&identity).await?;

        if !self
            .announcements
            .record_click(id, user, Utc::now())
            .await?
        {
            return Err(AnnouncementError::NotFound { id }.into());
        }

        Ok(())
    }

    async fn list_all_announcements(
        &self,
        identity: Identity,
        command: ListAnnouncementsCommand,
    ) -> Result<AnnouncementPage<ReportedAnnouncement>, CoreError> {
        self.policy
            .require(identity, PlatformRight::ViewEstate)
            .await?;

        self.announcements
            .list_all(command.cursor.as_ref(), command.limit)
            .await
    }

    async fn create_announcement(
        &self,
        identity: Identity,
        command: CreateAnnouncementCommand,
    ) -> Result<ReportedAnnouncement, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let now = Utc::now();
        let mut announcement = Announcement::draft(
            AnnouncementId(generate_uuid_v7()),
            AnnouncementTitle::from_str(command.title.as_str())?,
            command.category.parse()?,
            Points::try_from(command.points)?,
            now,
        );
        announcement.important = command.important;
        announcement.action = command.action.map(Action::try_from).transpose()?;
        announcement.expire(command.expires_at, now)?;
        announcement.audience = self.audience(command.audience).await?;

        self.announcements.insert(&announcement).await?;
        self.record(
            &identity,
            FleetAuditAction::AnnouncementCreated,
            announcement.id,
            None,
            now,
        )
        .await?;

        Ok(ReportedAnnouncement {
            announcement,
            stats: AnnouncementStats::default(),
        })
    }

    async fn update_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
        command: UpdateAnnouncementCommand,
    ) -> Result<ReportedAnnouncement, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let mut announcement = self.existing(id).await?;
        let now = Utc::now();
        let mut fields = Vec::new();

        if let Some(title) = command.title {
            announcement.title = AnnouncementTitle::from_str(title.as_str())?;
            fields.push("title");
        }
        if let Some(category) = command.category {
            announcement.category = category.parse()?;
            fields.push("category");
        }
        if let Some(important) = command.important {
            announcement.important = important;
            fields.push("important");
        }
        if let Some(points) = command.points {
            announcement.points = Points::try_from(points)?;
            fields.push("points");
        }
        if let Some(action) = command.action {
            announcement.action = action.map(Action::try_from).transpose()?;
            fields.push("action");
        }
        if let Some(expires_at) = command.expires_at {
            announcement.expire(expires_at, now)?;
            fields.push("expires_at");
        }
        if let Some(audience) = command.audience {
            announcement.audience = self.audience(audience).await?;
            fields.push("audience");
        }
        announcement.updated_at = now;

        self.announcements.update(&announcement).await?;
        self.record(
            &identity,
            FleetAuditAction::AnnouncementUpdated,
            id,
            Some(AuditChange::new(json!({}), json!({ "fields": fields }))?),
            now,
        )
        .await?;

        self.reported(announcement).await
    }

    async fn publish_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
        at: Option<DateTime<Utc>>,
    ) -> Result<ReportedAnnouncement, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let mut announcement = self.existing(id).await?;
        let now = Utc::now();
        let before = announcement.state(now);
        announcement.publish(at, now)?;

        self.announcements.update(&announcement).await?;
        self.record(
            &identity,
            match at {
                Some(_) => FleetAuditAction::AnnouncementScheduled,
                None => FleetAuditAction::AnnouncementPublished,
            },
            id,
            Some(AuditChange::new(
                json!({ "state": before.as_str() }),
                json!({ "state": announcement.state(now).as_str() }),
            )?),
            now,
        )
        .await?;

        self.reported(announcement).await
    }

    async fn unpublish_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> Result<ReportedAnnouncement, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let mut announcement = self.existing(id).await?;
        let now = Utc::now();
        let before = announcement.state(now);
        announcement.unpublish(now)?;

        self.announcements.update(&announcement).await?;
        self.record(
            &identity,
            FleetAuditAction::AnnouncementUnpublished,
            id,
            Some(AuditChange::new(
                json!({ "state": before.as_str() }),
                json!({ "state": announcement.state(now).as_str() }),
            )?),
            now,
        )
        .await?;

        self.reported(announcement).await
    }

    async fn delete_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> Result<(), CoreError> {
        let image = self.delete(identity, id).await?;
        discard_image(&self.images, image).await;

        Ok(())
    }

    async fn set_announcement_image(
        &self,
        identity: Identity,
        id: AnnouncementId,
        bytes: Vec<u8>,
    ) -> Result<ReportedAnnouncement, CoreError> {
        let replaced = self.replace_image(identity, id, Some(bytes)).await?;
        discard_image(&self.images, replaced.discarded).await;

        Ok(replaced.announcement)
    }

    async fn remove_announcement_image(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> Result<ReportedAnnouncement, CoreError> {
        let replaced = self.replace_image(identity, id, None).await?;
        discard_image(&self.images, replaced.discarded).await;

        Ok(replaced.announcement)
    }

    async fn announcement_image(&self, key: String) -> Result<ImageBytes, CoreError> {
        read_image(&self.images, &key).await
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    };

    use chrono::Duration;
    use uuid::Uuid;

    use super::*;
    use crate::{
        announcements::{
            AnnouncementCursor, AnnouncementState, ImageFormat,
            commands::{ActionInput, ActionTargetInput, PointInput},
        },
        audit::fleet::fixtures::Recording,
        organisation::OrganisationId,
        platform::PlatformRights,
        user::User,
    };

    #[derive(Default)]
    struct World {
        items: Vec<Announcement>,
        users: HashMap<String, (UserId, DateTime<Utc>)>,
        organisations: Vec<OrganisationId>,
        members: Vec<(UserId, OrganisationId)>,
        reads: HashMap<(AnnouncementId, UserId), bool>,
    }

    impl World {
        fn reaches(&self, item: &Announcement, user: UserId, now: DateTime<Utc>) -> bool {
            item.state(now) == AnnouncementState::Live
                && match &item.audience {
                    Audience::Everyone => true,
                    Audience::Organisations(ids) => {
                        self.members.iter().any(|(member, organisation)| {
                            *member == user && ids.contains(organisation)
                        })
                    }
                }
        }

        fn joined(&self, user: UserId) -> DateTime<Utc> {
            self.users
                .values()
                .find(|(id, _)| *id == user)
                .map(|(_, created_at)| *created_at)
                .expect("a known user")
        }

        fn stats(&self, id: AnnouncementId) -> AnnouncementStats {
            let reads = self.reads.iter().filter(|((read, _), _)| *read == id);

            AnnouncementStats {
                views: reads.clone().count() as u64,
                clicks: reads.filter(|(_, clicked)| **clicked).count() as u64,
            }
        }
    }

    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<World>>);

    impl Shared {
        fn add_user(&self, sub: &str, created_at: DateTime<Utc>) -> UserId {
            let id = UserId(generate_uuid_v7());
            self.0
                .lock()
                .unwrap()
                .users
                .insert(sub.to_string(), (id, created_at));
            id
        }

        fn add_member(&self, sub: &str, organisation: OrganisationId) {
            let user = self.add_user(sub, long_ago());
            let mut world = self.0.lock().unwrap();
            if !world.organisations.contains(&organisation) {
                world.organisations.push(organisation);
            }
            world.members.push((user, organisation));
        }

        fn stored(&self) -> Vec<Announcement> {
            self.0.lock().unwrap().items.clone()
        }

        fn read_count(&self) -> usize {
            self.0.lock().unwrap().reads.len()
        }
    }

    impl AnnouncementRepository for Shared {
        async fn insert(&self, announcement: &Announcement) -> Result<(), CoreError> {
            self.0.lock().unwrap().items.push(announcement.clone());
            Ok(())
        }

        async fn find_for_update(
            &self,
            id: AnnouncementId,
        ) -> Result<Option<Announcement>, CoreError> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .items
                .iter()
                .find(|item| item.id == id)
                .cloned())
        }

        async fn update(&self, announcement: &Announcement) -> Result<(), CoreError> {
            let mut world = self.0.lock().unwrap();
            if let Some(item) = world
                .items
                .iter_mut()
                .find(|item| item.id == announcement.id)
            {
                *item = announcement.clone();
            }
            Ok(())
        }

        async fn delete(&self, id: AnnouncementId) -> Result<bool, CoreError> {
            let mut world = self.0.lock().unwrap();
            let before = world.items.len();
            world.items.retain(|item| item.id != id);
            world.reads.retain(|(read, _), _| *read != id);
            Ok(world.items.len() != before)
        }

        async fn unknown_organisations(
            &self,
            ids: &[OrganisationId],
        ) -> Result<Vec<OrganisationId>, CoreError> {
            let world = self.0.lock().unwrap();

            Ok(ids
                .iter()
                .filter(|id| !world.organisations.contains(id))
                .copied()
                .collect())
        }

        async fn list_reaching(
            &self,
            user: UserId,
            now: DateTime<Utc>,
            _cursor: Option<&AnnouncementCursor>,
            limit: usize,
        ) -> Result<AnnouncementPage, CoreError> {
            let world = self.0.lock().unwrap();
            let mut announcements: Vec<_> = world
                .items
                .iter()
                .filter(|item| world.reaches(item, user, now))
                .cloned()
                .collect();
            announcements.sort_by_key(|item| std::cmp::Reverse(item.published_at));
            announcements.truncate(limit);

            Ok(AnnouncementPage {
                announcements,
                next_cursor: None,
            })
        }

        async fn list_all(
            &self,
            _cursor: Option<&AnnouncementCursor>,
            limit: usize,
        ) -> Result<AnnouncementPage<ReportedAnnouncement>, CoreError> {
            let world = self.0.lock().unwrap();
            let mut items = world.items.clone();
            items.sort_by_key(|item| std::cmp::Reverse(item.created_at));
            items.truncate(limit);

            Ok(AnnouncementPage {
                announcements: items
                    .into_iter()
                    .map(|announcement| ReportedAnnouncement {
                        stats: world.stats(announcement.id),
                        announcement,
                    })
                    .collect(),
                next_cursor: None,
            })
        }

        async fn stats(&self, id: AnnouncementId) -> Result<AnnouncementStats, CoreError> {
            Ok(self.0.lock().unwrap().stats(id))
        }

        async fn unread(
            &self,
            user: UserId,
            now: DateTime<Utc>,
        ) -> Result<UnreadAnnouncements, CoreError> {
            let world = self.0.lock().unwrap();
            let joined = world.joined(user);
            let mut unread: Vec<_> = world
                .items
                .iter()
                .filter(|item| world.reaches(item, user, now))
                .filter(|item| item.published_at.is_some_and(|at| at > joined))
                .filter(|item| !world.reads.contains_key(&(item.id, user)))
                .collect();
            unread.sort_by_key(|item| std::cmp::Reverse(item.published_at));

            Ok(UnreadAnnouncements {
                count: unread.len() as u64,
                important: unread.into_iter().find(|item| item.important).cloned(),
            })
        }

        async fn record_reads(&self, user: UserId, now: DateTime<Utc>) -> Result<(), CoreError> {
            let mut world = self.0.lock().unwrap();
            let reaching: Vec<_> = world
                .items
                .iter()
                .filter(|item| world.reaches(item, user, now))
                .map(|item| item.id)
                .collect();
            for id in reaching {
                world.reads.entry((id, user)).or_insert(false);
            }
            Ok(())
        }

        async fn record_read(
            &self,
            id: AnnouncementId,
            user: UserId,
            now: DateTime<Utc>,
        ) -> Result<bool, CoreError> {
            let mut world = self.0.lock().unwrap();
            let reaches = world
                .items
                .iter()
                .any(|item| item.id == id && world.reaches(item, user, now));
            if reaches {
                world.reads.entry((id, user)).or_insert(false);
            }
            Ok(reaches)
        }

        async fn record_click(
            &self,
            id: AnnouncementId,
            user: UserId,
            now: DateTime<Utc>,
        ) -> Result<bool, CoreError> {
            let mut world = self.0.lock().unwrap();
            let reaches = world
                .items
                .iter()
                .any(|item| item.id == id && world.reaches(item, user, now));
            if reaches {
                world.reads.insert((id, user), true);
            }
            Ok(reaches)
        }
    }

    impl UserRepository for Shared {
        async fn upsert_by_email(&self, _user: &User) -> Result<User, CoreError> {
            unreachable!("nothing here writes a user")
        }

        async fn find_by_sub(&self, sub: &str) -> Result<Option<User>, CoreError> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .users
                .get(sub)
                .map(|(id, created_at)| User {
                    id: *id,
                    email: format!("{sub}@test"),
                    name: sub.to_string(),
                    sub: sub.to_string(),
                    created_at: *created_at,
                    updated_at: *created_at,
                }))
        }

        async fn find_by_email(&self, _email: &str) -> Result<Option<User>, CoreError> {
            unreachable!("nothing here looks a user up by email")
        }
    }

    struct Holding(PlatformRights);

    impl PlatformPolicy for Holding {
        async fn require(
            &self,
            _identity: Identity,
            right: PlatformRight,
        ) -> Result<(), CoreError> {
            if self.0.holds(right) {
                return Ok(());
            }

            Err(CoreError::MissingPlatformRight {
                right: right.to_string(),
            })
        }

        async fn rights_of(&self, _identity: Identity) -> Result<PlatformRights, CoreError> {
            Ok(self.0.clone())
        }
    }

    #[derive(Clone, Default)]
    struct Images {
        objects: Arc<Mutex<HashMap<ImageKey, Vec<u8>>>>,
        keeps_everything: bool,
    }

    impl Images {
        fn keys(&self) -> Vec<ImageKey> {
            self.objects.lock().unwrap().keys().cloned().collect()
        }
    }

    impl AnnouncementImageStore for Images {
        async fn put(&self, key: &ImageKey, image: &ImageBytes) -> Result<(), CoreError> {
            self.objects
                .lock()
                .unwrap()
                .insert(key.clone(), image.as_slice().to_vec());
            Ok(())
        }

        async fn get(&self, key: &ImageKey) -> Result<Option<Vec<u8>>, CoreError> {
            Ok(self.objects.lock().unwrap().get(key).cloned())
        }

        async fn delete(&self, key: &ImageKey) -> Result<(), CoreError> {
            if self.keeps_everything {
                return Err(CoreError::InternalError("the store is away".to_string()));
            }

            self.objects.lock().unwrap().remove(key);
            Ok(())
        }
    }

    struct NoImages;

    impl AnnouncementImageStore for NoImages {
        async fn put(&self, _key: &ImageKey, _image: &ImageBytes) -> Result<(), CoreError> {
            Err(AnnouncementError::ImagesUnavailable.into())
        }

        async fn get(&self, _key: &ImageKey) -> Result<Option<Vec<u8>>, CoreError> {
            Err(AnnouncementError::ImagesUnavailable.into())
        }

        async fn delete(&self, _key: &ImageKey) -> Result<(), CoreError> {
            Err(AnnouncementError::ImagesUnavailable.into())
        }
    }

    type Service<I = Images> = AnnouncementServiceImpl<Shared, Holding, Shared, Recording, I>;

    fn identity(sub: &str) -> Identity {
        Identity::User(autharie_auth::User {
            scopes: Vec::new(),
            act: None,
            id: sub.to_string(),
            username: sub.to_string(),
            email: None,
            name: None,
            roles: vec![],
        })
    }

    fn service(rights: PlatformRights) -> (Service, Shared, Recording) {
        service_storing(rights, Images::default())
    }

    fn service_storing<I: AnnouncementImageStore>(
        rights: PlatformRights,
        images: I,
    ) -> (Service<I>, Shared, Recording) {
        let world = Shared::default();
        let fleet = Recording::new();

        (
            AnnouncementServiceImpl::new(
                world.clone(),
                Holding(rights),
                world.clone(),
                fleet.clone(),
                images,
            ),
            world,
            fleet,
        )
    }

    fn png(length: usize) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        bytes.resize(length.max(bytes.len()), 0);
        bytes
    }

    fn jpeg() -> Vec<u8> {
        vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F']
    }

    fn operator() -> PlatformRights {
        PlatformRights::of([PlatformRight::OperateFleet, PlatformRight::ViewEstate])
    }

    fn long_ago() -> DateTime<Utc> {
        Utc::now() - Duration::hours(1)
    }

    fn in_an_hour() -> DateTime<Utc> {
        Utc::now() + Duration::hours(1)
    }

    fn organisation(n: u128) -> OrganisationId {
        OrganisationId(Uuid::from_u128(n))
    }

    fn point(text: &str) -> PointInput {
        PointInput {
            icon: "rocket".to_string(),
            title: "A point".to_string(),
            text: text.to_string(),
        }
    }

    fn create(title: &str) -> CreateAnnouncementCommand {
        CreateAnnouncementCommand {
            title: title.to_string(),
            category: "new".to_string(),
            important: false,
            points: vec![point("What changed.")],
            action: None,
            audience: AudienceInput::Everyone,
            expires_at: None,
        }
    }

    async fn drafted(service: &Service, command: CreateAnnouncementCommand) -> Announcement {
        service
            .create_announcement(identity("staff"), command)
            .await
            .expect("created")
            .announcement
    }

    async fn published(service: &Service, command: CreateAnnouncementCommand) -> Announcement {
        let created = drafted(service, command).await;

        service
            .publish_announcement(identity("staff"), created.id, None)
            .await
            .expect("published")
            .announcement
    }

    fn page() -> ListAnnouncementsCommand {
        ListAnnouncementsCommand::new(None)
    }

    async fn titles(service: &Service, sub: &str) -> Vec<String> {
        service
            .list_published_announcements(identity(sub), page())
            .await
            .expect("listed")
            .announcements
            .into_iter()
            .map(|item| item.title.as_str().to_string())
            .collect()
    }

    async fn unread(service: &Service, sub: &str) -> UnreadAnnouncements {
        service
            .unread_announcements(identity(sub))
            .await
            .expect("counted")
    }

    fn field_of(error: CoreError) -> &'static str {
        let CoreError::Announcement(AnnouncementError::Invalid { field, .. }) = error else {
            panic!("not a bound violation: {error}");
        };
        field
    }

    #[tokio::test]
    async fn a_user_lists_what_is_live_and_never_a_draft_or_a_scheduled_one() {
        let (service, world, _) = service(operator());
        world.add_user("someone", long_ago());
        published(&service, create("live")).await;
        drafted(&service, create("hidden")).await;
        let later = drafted(&service, create("later")).await;
        service
            .publish_announcement(identity("staff"), later.id, Some(in_an_hour()))
            .await
            .expect("scheduled");

        let staff = service
            .list_all_announcements(identity("staff"), page())
            .await
            .expect("listed");

        assert_eq!(titles(&service, "someone").await, ["live"]);
        assert_eq!(unread(&service, "someone").await.count, 1);
        assert_eq!(staff.announcements.len(), 3);
    }

    #[tokio::test]
    async fn spec_ann2_1_an_announcement_for_an_organisation_reaches_only_its_members() {
        let (service, world, _) = service(operator());
        world.add_member("member-of-a", organisation(1));
        world.add_member("member-of-b", organisation(2));
        published(
            &service,
            CreateAnnouncementCommand {
                audience: AudienceInput::Organisations(vec![organisation(1)]),
                ..create("for a")
            },
        )
        .await;

        assert_eq!(titles(&service, "member-of-a").await, ["for a"]);
        assert_eq!(unread(&service, "member-of-a").await.count, 1);
        assert!(titles(&service, "member-of-b").await.is_empty());
        assert_eq!(unread(&service, "member-of-b").await.count, 0);
    }

    #[tokio::test]
    async fn an_audience_naming_an_unknown_organisation_is_refused() {
        let (service, world, fleet) = service(operator());
        world.add_member("member-of-a", organisation(1));

        let refused = service
            .create_announcement(
                identity("staff"),
                CreateAnnouncementCommand {
                    audience: AudienceInput::Organisations(vec![organisation(1), organisation(9)]),
                    ..create("for nobody")
                },
            )
            .await
            .expect_err("unknown organisation");

        assert_eq!(field_of(refused), "audience.organisation_ids");
        assert!(world.stored().is_empty());
        assert!(fleet.entries().is_empty());
    }

    #[tokio::test]
    async fn spec_ann2_5_a_read_survives_unpublishing_editing_and_republishing() {
        let (service, world, _) = service(operator());
        world.add_user("reader", long_ago());
        world.add_user("other", long_ago());
        let news = published(&service, create("news")).await;
        service
            .mark_announcements_seen(identity("reader"))
            .await
            .expect("seen");

        service
            .unpublish_announcement(identity("staff"), news.id)
            .await
            .expect("unpublished");
        assert!(titles(&service, "reader").await.is_empty());
        service
            .update_announcement(
                identity("staff"),
                news.id,
                UpdateAnnouncementCommand {
                    title: Some("news, corrected".to_string()),
                    ..Default::default()
                },
            )
            .await
            .expect("edited");
        let republished = service
            .publish_announcement(identity("staff"), news.id, None)
            .await
            .expect("republished");

        assert_eq!(titles(&service, "reader").await, ["news, corrected"]);
        assert_eq!(unread(&service, "reader").await.count, 0);
        assert_eq!(unread(&service, "other").await.count, 1);
        assert_eq!(republished.stats.views, 1);
    }

    #[tokio::test]
    async fn spec_ann2_6_the_newest_unread_important_announcement_is_handed_out_until_it_is_seen() {
        let (service, world, _) = service(operator());
        world.add_user("reader", long_ago());
        published(&service, create("ordinary")).await;
        let important = published(
            &service,
            CreateAnnouncementCommand {
                important: true,
                ..create("maintenance tonight")
            },
        )
        .await;

        let before = unread(&service, "reader").await;
        service
            .mark_announcement_seen(identity("reader"), important.id)
            .await
            .expect("seen");
        let after = unread(&service, "reader").await;

        assert_eq!(before.count, 2);
        assert_eq!(before.important.map(|item| item.id), Some(important.id));
        assert_eq!(after.count, 1);
        assert!(after.important.is_none());
    }

    #[tokio::test]
    async fn spec_ann2_7_views_count_readers_and_clicks_count_those_who_pressed_the_button() {
        let (service, world, _) = service(operator());
        world.add_user("one", long_ago());
        world.add_user("two", long_ago());
        let news = published(&service, create("news")).await;

        service
            .mark_announcements_seen(identity("one"))
            .await
            .expect("seen");
        for _ in 0..2 {
            service
                .record_announcement_click(identity("two"), news.id)
                .await
                .expect("clicked");
        }
        let listed = service
            .list_all_announcements(identity("staff"), page())
            .await
            .expect("listed");

        assert_eq!(
            listed.announcements[0].stats,
            AnnouncementStats {
                views: 2,
                clicks: 1
            }
        );
        assert_eq!(unread(&service, "two").await.count, 0);
    }

    #[tokio::test]
    async fn spec_ann2_8_a_value_outside_its_bounds_names_the_field_and_stores_nothing() {
        let (service, world, fleet) = service(operator());
        let attempt = |command: CreateAnnouncementCommand| {
            let service = &service;
            async move {
                field_of(
                    service
                        .create_announcement(identity("staff"), command)
                        .await
                        .expect_err("refused"),
                )
            }
        };

        assert_eq!(attempt(create(&"a".repeat(121))).await, "title");
        assert_eq!(
            attempt(CreateAnnouncementCommand {
                category: "urgent".to_string(),
                ..create("t")
            })
            .await,
            "category"
        );
        assert_eq!(
            attempt(CreateAnnouncementCommand {
                points: Vec::new(),
                ..create("t")
            })
            .await,
            "points"
        );
        assert_eq!(
            attempt(CreateAnnouncementCommand {
                points: vec![point("t"); 7],
                ..create("t")
            })
            .await,
            "points"
        );
        assert_eq!(
            attempt(CreateAnnouncementCommand {
                points: vec![PointInput {
                    title: "a".repeat(61),
                    ..point("t")
                }],
                ..create("t")
            })
            .await,
            "points.title"
        );
        assert_eq!(
            attempt(CreateAnnouncementCommand {
                points: vec![point(&"a".repeat(241))],
                ..create("t")
            })
            .await,
            "points.text"
        );
        assert_eq!(
            attempt(CreateAnnouncementCommand {
                points: vec![PointInput {
                    icon: "unicorn".to_string(),
                    ..point("t")
                }],
                ..create("t")
            })
            .await,
            "points.icon"
        );
        assert_eq!(
            attempt(CreateAnnouncementCommand {
                action: Some(ActionInput {
                    label: "Open".to_string(),
                    target: ActionTargetInput::Url("http://insecure.test".to_string()),
                }),
                ..create("t")
            })
            .await,
            "action.url"
        );
        assert_eq!(
            attempt(CreateAnnouncementCommand {
                action: Some(ActionInput {
                    label: "a".repeat(31),
                    target: ActionTargetInput::Page("deployment.backups".to_string()),
                }),
                ..create("t")
            })
            .await,
            "action.label"
        );
        assert_eq!(
            attempt(CreateAnnouncementCommand {
                audience: AudienceInput::Organisations(Vec::new()),
                ..create("t")
            })
            .await,
            "audience.organisation_ids"
        );
        assert_eq!(
            attempt(CreateAnnouncementCommand {
                expires_at: Some(long_ago()),
                ..create("t")
            })
            .await,
            "expires_at"
        );
        assert!(world.stored().is_empty());
        assert!(fleet.entries().is_empty());
    }

    #[tokio::test]
    async fn an_invalid_edit_changes_nothing() {
        let (service, world, fleet) = service(operator());
        let created = drafted(&service, create("title")).await;

        let refused = service
            .update_announcement(
                identity("staff"),
                created.id,
                UpdateAnnouncementCommand {
                    title: Some("fine".to_string()),
                    points: Some(Vec::new()),
                    ..Default::default()
                },
            )
            .await
            .expect_err("points");

        assert_eq!(field_of(refused), "points");
        assert_eq!(world.stored(), vec![created]);
        assert_eq!(fleet.entries().len(), 1);
    }

    #[tokio::test]
    async fn an_edit_replaces_what_it_names_and_clears_what_it_nulls() {
        let (service, world, _) = service(operator());
        world.add_member("member", organisation(1));
        let created = drafted(
            &service,
            CreateAnnouncementCommand {
                action: Some(ActionInput {
                    label: "Open backups".to_string(),
                    target: ActionTargetInput::Page("deployment.backups".to_string()),
                }),
                expires_at: Some(in_an_hour()),
                ..create("title")
            },
        )
        .await;

        let edited = service
            .update_announcement(
                identity("staff"),
                created.id,
                UpdateAnnouncementCommand {
                    category: Some("maintenance".to_string()),
                    important: Some(true),
                    points: Some(vec![point("first"), point("second")]),
                    action: Some(None),
                    audience: Some(AudienceInput::Organisations(vec![organisation(1)])),
                    expires_at: Some(None),
                    ..Default::default()
                },
            )
            .await
            .expect("edited")
            .announcement;

        assert_eq!(edited.title, created.title);
        assert_eq!(edited.category.as_str(), "maintenance");
        assert!(edited.important);
        assert_eq!(edited.points.as_slice().len(), 2);
        assert!(edited.action.is_none());
        assert_eq!(edited.audience.organisation_ids(), [organisation(1)]);
        assert!(edited.expires_at.is_none());
        assert_eq!(world.stored(), vec![edited]);
    }

    #[tokio::test]
    async fn spec_ann2_11_a_publication_that_makes_no_sense_is_refused() {
        let (service, _, _) = service(operator());
        let live = published(&service, create("live")).await;
        let draft = drafted(&service, create("draft")).await;
        let ending = drafted(
            &service,
            CreateAnnouncementCommand {
                expires_at: Some(in_an_hour()),
                ..create("ending")
            },
        )
        .await;

        let in_the_past = service
            .publish_announcement(identity("staff"), draft.id, Some(long_ago()))
            .await
            .expect_err("in the past");
        let after_its_end = service
            .publish_announcement(
                identity("staff"),
                ending.id,
                Some(in_an_hour() + Duration::hours(1)),
            )
            .await
            .expect_err("after its end");
        let twice = service
            .publish_announcement(identity("staff"), live.id, None)
            .await
            .expect_err("twice");
        let never_published = service
            .unpublish_announcement(identity("staff"), draft.id)
            .await
            .expect_err("a draft");

        assert_eq!(field_of(in_the_past), "at");
        assert_eq!(field_of(after_its_end), "expires_at");
        assert!(matches!(
            twice,
            CoreError::Announcement(AnnouncementError::AlreadyPublished { .. })
        ));
        assert!(matches!(
            never_published,
            CoreError::Announcement(AnnouncementError::NotPublished { .. })
        ));
    }

    #[tokio::test]
    async fn spec_ann2_12_seen_and_click_outside_the_audience_are_not_found_and_store_nothing() {
        let (service, world, _) = service(operator());
        world.add_member("member-of-a", organisation(1));
        world.add_member("member-of-b", organisation(2));
        let for_a = published(
            &service,
            CreateAnnouncementCommand {
                audience: AudienceInput::Organisations(vec![organisation(1)]),
                ..create("for a")
            },
        )
        .await;
        let draft = drafted(&service, create("draft")).await;

        let refusals = [
            service
                .mark_announcement_seen(identity("member-of-b"), for_a.id)
                .await,
            service
                .record_announcement_click(identity("member-of-b"), for_a.id)
                .await,
            service
                .mark_announcement_seen(identity("member-of-a"), draft.id)
                .await,
            service
                .record_announcement_click(
                    identity("member-of-a"),
                    AnnouncementId(Uuid::from_u128(404)),
                )
                .await,
        ];

        for refused in refusals {
            assert!(matches!(
                refused,
                Err(CoreError::Announcement(AnnouncementError::NotFound { .. }))
            ));
        }
        assert_eq!(world.read_count(), 0);
    }

    #[tokio::test]
    async fn spec_ann2_14_each_write_adds_one_entry_and_none_carries_a_point() {
        let (service, _, fleet) = service(operator());
        let created = drafted(
            &service,
            CreateAnnouncementCommand {
                points: vec![point("a very particular sentence")],
                ..create("title")
            },
        )
        .await;
        let staff = identity("staff");

        service
            .update_announcement(
                staff.clone(),
                created.id,
                UpdateAnnouncementCommand {
                    points: Some(vec![point("another very particular sentence")]),
                    ..Default::default()
                },
            )
            .await
            .expect("edited");
        service
            .publish_announcement(staff.clone(), created.id, Some(in_an_hour()))
            .await
            .expect("scheduled");
        service
            .publish_announcement(staff.clone(), created.id, None)
            .await
            .expect("published");
        service
            .unpublish_announcement(staff.clone(), created.id)
            .await
            .expect("unpublished");
        service
            .set_announcement_image(staff.clone(), created.id, png(64))
            .await
            .expect("an image");
        service
            .remove_announcement_image(staff.clone(), created.id)
            .await
            .expect("no image");
        service
            .remove_announcement_image(staff.clone(), created.id)
            .await
            .expect("still no image");
        service
            .delete_announcement(staff, created.id)
            .await
            .expect("deleted");

        let entries = fleet.entries();
        let actions: Vec<_> = entries.iter().map(|entry| entry.action).collect();
        assert_eq!(
            actions,
            vec![
                FleetAuditAction::AnnouncementCreated,
                FleetAuditAction::AnnouncementUpdated,
                FleetAuditAction::AnnouncementScheduled,
                FleetAuditAction::AnnouncementPublished,
                FleetAuditAction::AnnouncementUnpublished,
                FleetAuditAction::AnnouncementImageSet,
                FleetAuditAction::AnnouncementImageRemoved,
                FleetAuditAction::AnnouncementDeleted,
            ]
        );
        for entry in &entries {
            assert_eq!(entry.target, FleetTarget::Announcement { id: created.id });
            let written = serde_json::to_string(entry).unwrap();
            assert!(!written.contains("particular"), "{written}");
            assert!(!written.contains("title"), "{written}");
            assert!(written.contains("operator"), "{written}");
        }
    }

    #[tokio::test]
    async fn spec_ann2_15_every_write_needs_operate_fleet_and_the_staff_list_needs_view_estate() {
        let (service, _, fleet) = service(PlatformRights::of([PlatformRight::ViewEstate]));
        let id = AnnouncementId(Uuid::from_u128(1));
        let reader = || identity("reader");

        let refusals = [
            service
                .create_announcement(reader(), create("t"))
                .await
                .map(drop),
            service
                .update_announcement(reader(), id, UpdateAnnouncementCommand::default())
                .await
                .map(drop),
            service
                .publish_announcement(reader(), id, None)
                .await
                .map(drop),
            service.unpublish_announcement(reader(), id).await.map(drop),
            service
                .set_announcement_image(reader(), id, png(64))
                .await
                .map(drop),
            service
                .remove_announcement_image(reader(), id)
                .await
                .map(drop),
            service.delete_announcement(reader(), id).await,
        ];

        for refused in refusals {
            assert!(matches!(
                refused,
                Err(CoreError::MissingPlatformRight { ref right }) if right == "operate_fleet"
            ));
        }
        assert!(fleet.entries().is_empty());
        assert!(service.images.keys().is_empty());

        let (writer_only, _, _) = self::service(PlatformRights::of([PlatformRight::OperateFleet]));
        assert!(matches!(
            writer_only.list_all_announcements(identity("writer"), page()).await,
            Err(CoreError::MissingPlatformRight { ref right }) if right == "view_estate"
        ));
    }

    #[tokio::test]
    async fn an_unknown_id_is_not_found_on_every_write() {
        let (service, _, fleet) = service(operator());
        let unknown = AnnouncementId(Uuid::from_u128(404));
        let staff = || identity("staff");

        let refusals = [
            service
                .update_announcement(staff(), unknown, UpdateAnnouncementCommand::default())
                .await
                .map(drop),
            service
                .publish_announcement(staff(), unknown, None)
                .await
                .map(drop),
            service
                .unpublish_announcement(staff(), unknown)
                .await
                .map(drop),
            service
                .set_announcement_image(staff(), unknown, png(64))
                .await
                .map(drop),
            service
                .remove_announcement_image(staff(), unknown)
                .await
                .map(drop),
            service.delete_announcement(staff(), unknown).await,
        ];

        for refused in refusals {
            assert!(matches!(
                refused,
                Err(CoreError::Announcement(AnnouncementError::NotFound { .. }))
            ));
        }
        assert!(fleet.entries().is_empty());
        assert!(service.images.keys().is_empty());
    }

    #[tokio::test]
    async fn spec_ann2_9_an_image_too_heavy_or_of_another_kind_is_refused_and_nothing_is_stored() {
        let (service, world, fleet) = service(operator());
        let created = drafted(&service, create("title")).await;
        let entries_before = fleet.entries().len();
        let staff = || identity("staff");

        let too_heavy = service
            .set_announcement_image(staff(), created.id, png(3 * 1024 * 1024))
            .await;
        let svg = service
            .set_announcement_image(
                staff(),
                created.id,
                b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>".to_vec(),
            )
            .await;
        let text = service
            .set_announcement_image(staff(), created.id, b"not an image".to_vec())
            .await;

        assert!(matches!(
            too_heavy,
            Err(CoreError::Announcement(
                AnnouncementError::ImageTooLarge { .. }
            ))
        ));
        for refused in [svg, text] {
            assert!(matches!(
                refused,
                Err(CoreError::Announcement(AnnouncementError::UnsupportedImage))
            ));
        }
        assert!(service.images.keys().is_empty());
        assert_eq!(world.stored()[0].image, None);
        assert_eq!(fleet.entries().len(), entries_before);
    }

    #[tokio::test]
    async fn spec_ann2_10_an_image_is_read_by_its_key_until_another_upload_replaces_it() {
        let (service, world, _) = service(operator());
        let created = drafted(&service, create("title")).await;
        let staff = || identity("staff");

        let first = service
            .set_announcement_image(staff(), created.id, png(64))
            .await
            .expect("a first image")
            .announcement
            .image
            .expect("its key");
        let read = service
            .announcement_image(first.to_string())
            .await
            .expect("read without an identity");
        assert_eq!(read.format(), ImageFormat::Png);
        assert_eq!(read.into_vec(), png(64));

        let second = service
            .set_announcement_image(staff(), created.id, jpeg())
            .await
            .expect("a second image")
            .announcement
            .image
            .expect("its key");

        assert_ne!(first, second);
        assert_eq!(world.stored()[0].image, Some(second.clone()));
        assert_eq!(service.images.keys(), vec![second.clone()]);
        assert!(matches!(
            service.announcement_image(first.to_string()).await,
            Err(CoreError::Announcement(AnnouncementError::ImageNotFound))
        ));
        assert_eq!(
            service
                .announcement_image(second.to_string())
                .await
                .expect("the second image")
                .format(),
            ImageFormat::Jpeg
        );
    }

    #[tokio::test]
    async fn a_key_that_is_not_one_reads_as_no_image() {
        let (service, _, _) = service(operator());

        for key in ["", "nope", "../0123456789abcdef0123456789abcd"] {
            assert!(matches!(
                service.announcement_image(key.to_string()).await,
                Err(CoreError::Announcement(AnnouncementError::ImageNotFound))
            ));
        }
    }

    #[tokio::test]
    async fn removing_the_image_or_deleting_the_announcement_empties_the_store() {
        let (service, world, _) = service(operator());
        let kept = drafted(&service, create("kept")).await;
        let deleted = drafted(&service, create("deleted")).await;
        let staff = || identity("staff");
        for id in [kept.id, deleted.id] {
            service
                .set_announcement_image(staff(), id, png(64))
                .await
                .expect("an image");
        }

        let removed = service
            .remove_announcement_image(staff(), kept.id)
            .await
            .expect("removed");
        service
            .delete_announcement(staff(), deleted.id)
            .await
            .expect("deleted");

        assert_eq!(removed.announcement.image, None);
        assert_eq!(world.stored()[0].image, None);
        assert!(service.images.keys().is_empty());
    }

    #[tokio::test]
    async fn an_object_the_store_would_not_delete_does_not_fail_the_write() {
        let images = Images {
            keeps_everything: true,
            ..Images::default()
        };
        let (service, world, _) = service_storing(operator(), images);
        let created = drafted(&service, create("title")).await;
        let staff = || identity("staff");
        service
            .set_announcement_image(staff(), created.id, png(64))
            .await
            .expect("a first image");

        let replaced = service
            .set_announcement_image(staff(), created.id, jpeg())
            .await
            .expect("a second image");
        service
            .delete_announcement(staff(), created.id)
            .await
            .expect("deleted");

        assert!(replaced.announcement.image.is_some());
        assert!(world.stored().is_empty());
        assert_eq!(service.images.keys().len(), 2);
    }

    #[tokio::test]
    async fn without_a_store_an_image_is_unavailable_and_the_rest_works() {
        let (service, world, fleet) = service_storing(operator(), NoImages);
        let created = service
            .create_announcement(identity("staff"), create("title"))
            .await
            .expect("created")
            .announcement;
        let entries_before = fleet.entries().len();

        let set = service
            .set_announcement_image(identity("staff"), created.id, png(64))
            .await;
        let read = service
            .announcement_image(ImageKey::generate().to_string())
            .await;

        assert!(matches!(
            set,
            Err(CoreError::Announcement(
                AnnouncementError::ImagesUnavailable
            ))
        ));
        assert!(matches!(
            read,
            Err(CoreError::Announcement(
                AnnouncementError::ImagesUnavailable
            ))
        ));
        assert_eq!(world.stored()[0].image, None);
        assert_eq!(fleet.entries().len(), entries_before);
        service
            .delete_announcement(identity("staff"), created.id)
            .await
            .expect("deleted");
    }

    #[tokio::test]
    async fn a_caller_the_platform_does_not_know_is_refused() {
        let (service, _, _) = service(operator());

        assert!(matches!(
            service.unread_announcements(identity("stranger")).await,
            Err(CoreError::InvalidIdentity)
        ));
        assert!(matches!(
            service
                .list_published_announcements(identity("stranger"), page())
                .await,
            Err(CoreError::InvalidIdentity)
        ));
    }

    #[tokio::test]
    async fn an_announcement_published_before_the_account_existed_is_listed_but_not_unread() {
        let (service, world, _) = service(operator());
        published(&service, create("old news")).await;
        world.add_user("newcomer", Utc::now() + Duration::seconds(1));

        assert_eq!(titles(&service, "newcomer").await, ["old news"]);
        assert_eq!(unread(&service, "newcomer").await.count, 0);
    }
}
