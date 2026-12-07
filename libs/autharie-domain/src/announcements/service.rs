use autharie_auth::Identity;
use chrono::{DateTime, Utc};
use serde_json::json;

use crate::{
    CoreError,
    announcements::{
        Announcement, AnnouncementBody, AnnouncementError, AnnouncementId, AnnouncementLink,
        AnnouncementPage, AnnouncementTitle,
        commands::{
            CreateAnnouncementCommand, ListAnnouncementsCommand, UpdateAnnouncementCommand,
        },
        ports::{AnnouncementRepository, AnnouncementService},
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

pub struct AnnouncementServiceImpl<R, P, U, FA>
where
    R: AnnouncementRepository,
    P: PlatformPolicy,
    U: UserRepository,
    FA: FleetAuditRepository,
{
    announcements: R,
    policy: P,
    users: U,
    fleet_audit: FA,
}

impl<R, P, U, FA> AnnouncementServiceImpl<R, P, U, FA>
where
    R: AnnouncementRepository,
    P: PlatformPolicy,
    U: UserRepository,
    FA: FleetAuditRepository,
{
    pub fn new(announcements: R, policy: P, users: U, fleet_audit: FA) -> Self {
        Self {
            announcements,
            policy,
            users,
            fleet_audit,
        }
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
            .find(id)
            .await?
            .ok_or_else(|| AnnouncementError::NotFound { id }.into())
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

impl<R, P, U, FA> AnnouncementService for AnnouncementServiceImpl<R, P, U, FA>
where
    R: AnnouncementRepository,
    P: PlatformPolicy,
    U: UserRepository,
    FA: FleetAuditRepository,
{
    async fn list_published_announcements(
        &self,
        _identity: Identity,
        command: ListAnnouncementsCommand,
    ) -> Result<AnnouncementPage, CoreError> {
        self.announcements
            .list_published(command.cursor.as_ref(), command.limit)
            .await
    }

    async fn count_unread_announcements(&self, identity: Identity) -> Result<u64, CoreError> {
        let user = self.caller(&identity).await?;

        self.announcements.unread_count(user).await
    }

    async fn mark_announcements_seen(&self, identity: Identity) -> Result<(), CoreError> {
        let user = self.caller(&identity).await?;

        self.announcements.mark_seen(user, Utc::now()).await
    }

    async fn list_all_announcements(
        &self,
        identity: Identity,
        command: ListAnnouncementsCommand,
    ) -> Result<AnnouncementPage, CoreError> {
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
    ) -> Result<Announcement, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let title = AnnouncementTitle::try_from(command.title)?;
        let body = AnnouncementBody::try_from(command.body)?;
        let link = command.link.map(AnnouncementLink::try_from).transpose()?;

        let now = Utc::now();
        let announcement =
            Announcement::draft(AnnouncementId(generate_uuid_v7()), title, body, link, now);

        self.announcements.insert(&announcement).await?;
        self.record(
            &identity,
            FleetAuditAction::AnnouncementCreated,
            announcement.id,
            None,
            now,
        )
        .await?;

        Ok(announcement)
    }

    async fn update_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
        command: UpdateAnnouncementCommand,
    ) -> Result<Announcement, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let mut announcement = self.existing(id).await?;
        let mut fields = Vec::new();

        if let Some(title) = command.title {
            announcement.title = AnnouncementTitle::try_from(title)?;
            fields.push("title");
        }
        if let Some(body) = command.body {
            announcement.body = AnnouncementBody::try_from(body)?;
            fields.push("body");
        }
        if let Some(link) = command.link {
            announcement.link = link.map(AnnouncementLink::try_from).transpose()?;
            fields.push("link");
        }

        let now = Utc::now();
        announcement.updated_at = now;

        self.announcements.update_content(&announcement).await?;
        self.record(
            &identity,
            FleetAuditAction::AnnouncementUpdated,
            id,
            Some(AuditChange::new(json!({}), json!({ "fields": fields }))?),
            now,
        )
        .await?;

        Ok(announcement)
    }

    async fn publish_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> Result<Announcement, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let mut announcement = self.existing(id).await?;
        let now = Utc::now();
        announcement.publish(now)?;

        if !self.announcements.publish(id, now).await? {
            return Err(AnnouncementError::AlreadyPublished { id }.into());
        }

        self.record(
            &identity,
            FleetAuditAction::AnnouncementPublished,
            id,
            Some(AuditChange::new(
                json!({ "status": "draft" }),
                json!({ "status": "published" }),
            )?),
            now,
        )
        .await?;

        Ok(announcement)
    }

    async fn delete_announcement(
        &self,
        identity: Identity,
        id: AnnouncementId,
    ) -> Result<(), CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        if !self.announcements.delete(id).await? {
            return Err(AnnouncementError::NotFound { id }.into());
        }

        self.record(
            &identity,
            FleetAuditAction::AnnouncementDeleted,
            id,
            None,
            Utc::now(),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    };

    use chrono::Duration;

    use super::*;
    use crate::{
        announcements::{AnnouncementCursor, AnnouncementStatus},
        audit::fleet::fixtures::Recording,
        platform::PlatformRights,
        user::User,
    };

    #[derive(Default)]
    struct World {
        items: Vec<Announcement>,
        users: HashMap<String, (UserId, DateTime<Utc>)>,
        seen: HashMap<UserId, DateTime<Utc>>,
    }

    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<World>>);

    impl Shared {
        fn add_user(&self, sub: &str, created_at: DateTime<Utc>) {
            let id = UserId(generate_uuid_v7());
            self.0
                .lock()
                .unwrap()
                .users
                .insert(sub.to_string(), (id, created_at));
        }

        fn stored(&self) -> Vec<Announcement> {
            self.0.lock().unwrap().items.clone()
        }
    }

    impl AnnouncementRepository for Shared {
        async fn insert(&self, announcement: &Announcement) -> Result<(), CoreError> {
            self.0.lock().unwrap().items.push(announcement.clone());
            Ok(())
        }

        async fn find(&self, id: AnnouncementId) -> Result<Option<Announcement>, CoreError> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .items
                .iter()
                .find(|item| item.id == id)
                .cloned())
        }

        async fn update_content(&self, announcement: &Announcement) -> Result<(), CoreError> {
            let mut world = self.0.lock().unwrap();
            if let Some(item) = world
                .items
                .iter_mut()
                .find(|item| item.id == announcement.id)
            {
                item.title = announcement.title.clone();
                item.body = announcement.body.clone();
                item.link = announcement.link.clone();
                item.updated_at = announcement.updated_at;
            }
            Ok(())
        }

        async fn publish(&self, id: AnnouncementId, at: DateTime<Utc>) -> Result<bool, CoreError> {
            let mut world = self.0.lock().unwrap();
            let Some(item) = world
                .items
                .iter_mut()
                .find(|item| item.id == id && item.status == AnnouncementStatus::Draft)
            else {
                return Ok(false);
            };
            item.status = AnnouncementStatus::Published;
            item.published_at = Some(at);
            item.updated_at = at;
            Ok(true)
        }

        async fn delete(&self, id: AnnouncementId) -> Result<bool, CoreError> {
            let mut world = self.0.lock().unwrap();
            let before = world.items.len();
            world.items.retain(|item| item.id != id);
            Ok(world.items.len() != before)
        }

        async fn list_published(
            &self,
            _cursor: Option<&AnnouncementCursor>,
            limit: usize,
        ) -> Result<AnnouncementPage, CoreError> {
            let mut announcements: Vec<_> = self
                .0
                .lock()
                .unwrap()
                .items
                .iter()
                .filter(|item| item.status == AnnouncementStatus::Published)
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
        ) -> Result<AnnouncementPage, CoreError> {
            let mut announcements = self.0.lock().unwrap().items.clone();
            announcements.sort_by_key(|item| std::cmp::Reverse(item.created_at));
            announcements.truncate(limit);

            Ok(AnnouncementPage {
                announcements,
                next_cursor: None,
            })
        }

        async fn unread_count(&self, user: UserId) -> Result<u64, CoreError> {
            let world = self.0.lock().unwrap();
            let created_at = world
                .users
                .values()
                .find(|(id, _)| *id == user)
                .map(|(_, created_at)| *created_at)
                .unwrap();
            let since = world.seen.get(&user).copied().unwrap_or(created_at);

            Ok(world
                .items
                .iter()
                .filter(|item| item.status == AnnouncementStatus::Published)
                .filter(|item| item.published_at.is_some_and(|at| at > since))
                .count() as u64)
        }

        async fn mark_seen(&self, user: UserId, at: DateTime<Utc>) -> Result<(), CoreError> {
            self.0.lock().unwrap().seen.insert(user, at);
            Ok(())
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

    type Service = AnnouncementServiceImpl<Shared, Holding, Shared, Recording>;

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
        let world = Shared::default();
        let fleet = Recording::new();

        (
            AnnouncementServiceImpl::new(
                world.clone(),
                Holding(rights),
                world.clone(),
                fleet.clone(),
            ),
            world,
            fleet,
        )
    }

    fn operator() -> PlatformRights {
        PlatformRights::of([PlatformRight::OperateFleet, PlatformRight::ViewEstate])
    }

    fn long_ago() -> DateTime<Utc> {
        Utc::now() - Duration::hours(1)
    }

    fn create(title: &str, body: &str) -> CreateAnnouncementCommand {
        CreateAnnouncementCommand {
            title: title.to_string(),
            body: body.to_string(),
            link: None,
        }
    }

    async fn published(service: &Service, title: &str) -> Announcement {
        let created = service
            .create_announcement(identity("staff"), create(title, "body"))
            .await
            .expect("created");

        service
            .publish_announcement(identity("staff"), created.id)
            .await
            .expect("published")
    }

    fn page() -> ListAnnouncementsCommand {
        ListAnnouncementsCommand::new(None)
    }

    #[tokio::test]
    async fn a1_a_user_lists_what_is_published_and_never_a_draft() {
        let (service, world, _) = service(operator());
        world.add_user("someone", long_ago());
        published(&service, "live").await;
        service
            .create_announcement(identity("staff"), create("hidden", "body"))
            .await
            .expect("a draft");

        let seen = service
            .list_published_announcements(identity("someone"), page())
            .await
            .expect("listed");
        let staff = service
            .list_all_announcements(identity("staff"), page())
            .await
            .expect("listed");

        assert_eq!(seen.announcements.len(), 1);
        assert_eq!(seen.announcements[0].title.as_str(), "live");
        assert!(
            seen.announcements
                .iter()
                .all(|item| item.status == AnnouncementStatus::Published)
        );
        assert_eq!(staff.announcements.len(), 2);
    }

    #[tokio::test]
    async fn a1_a_draft_does_not_count_as_unread() {
        let (service, world, _) = service(operator());
        world.add_user("someone", long_ago());
        service
            .create_announcement(identity("staff"), create("hidden", "body"))
            .await
            .expect("a draft");

        let unread = service
            .count_unread_announcements(identity("someone"))
            .await
            .expect("counted");

        assert_eq!(unread, 0);
    }

    #[tokio::test]
    async fn a2_publishing_raises_unread_by_one_seen_clears_it_and_an_edit_keeps_it_clear() {
        let (service, world, _) = service(operator());
        world.add_user("someone", long_ago());
        let count = || service.count_unread_announcements(identity("someone"));
        assert_eq!(count().await.unwrap(), 0);

        let announcement = published(&service, "news").await;
        assert_eq!(count().await.unwrap(), 1);

        service
            .mark_announcements_seen(identity("someone"))
            .await
            .expect("seen");
        assert_eq!(count().await.unwrap(), 0);

        service
            .update_announcement(
                identity("staff"),
                announcement.id,
                UpdateAnnouncementCommand {
                    title: Some("news, fixed".to_string()),
                    ..Default::default()
                },
            )
            .await
            .expect("edited");
        assert_eq!(count().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn a3_a_user_created_after_the_publication_has_nothing_unread() {
        let (service, world, _) = service(operator());
        published(&service, "old news").await;
        world.add_user("newcomer", Utc::now() + Duration::hours(1));

        let unread = service
            .count_unread_announcements(identity("newcomer"))
            .await
            .expect("counted");

        assert_eq!(unread, 0);
    }

    #[tokio::test]
    async fn the_unread_count_of_somebody_the_platform_never_saw_is_refused() {
        let (service, _, _) = service(operator());

        let refused = service
            .count_unread_announcements(identity("ghost"))
            .await
            .expect_err("unknown user");

        assert!(matches!(refused, CoreError::InvalidIdentity));
    }

    #[tokio::test]
    async fn a4_every_write_needs_operate_fleet() {
        let (service, world, fleet) = service(PlatformRights::of([PlatformRight::ViewEstate]));
        let existing = Announcement::draft(
            AnnouncementId(generate_uuid_v7()),
            AnnouncementTitle::try_from("t").unwrap(),
            AnnouncementBody::try_from("b").unwrap(),
            None,
            Utc::now(),
        );
        world.insert(&existing).await.unwrap();

        let refusals = [
            service
                .create_announcement(identity("reader"), create("t", "b"))
                .await
                .map(|_| ()),
            service
                .update_announcement(
                    identity("reader"),
                    existing.id,
                    UpdateAnnouncementCommand::default(),
                )
                .await
                .map(|_| ()),
            service
                .publish_announcement(identity("reader"), existing.id)
                .await
                .map(|_| ()),
            service
                .delete_announcement(identity("reader"), existing.id)
                .await,
        ];

        for refused in refusals {
            assert!(matches!(
                refused,
                Err(CoreError::MissingPlatformRight { ref right }) if right == "operate_fleet"
            ));
        }
        assert_eq!(world.stored(), vec![existing]);
        assert!(fleet.entries().is_empty());
    }

    #[tokio::test]
    async fn a4_the_staff_listing_needs_view_estate() {
        let (service, _, _) = service(PlatformRights::of([PlatformRight::OperateFleet]));

        let refused = service
            .list_all_announcements(identity("writer"), page())
            .await
            .expect_err("refused");

        assert!(matches!(
            refused,
            CoreError::MissingPlatformRight { ref right } if right == "view_estate"
        ));
    }

    fn field_of(error: CoreError) -> &'static str {
        let CoreError::Announcement(AnnouncementError::Invalid { field, .. }) = error else {
            panic!("not a bound violation: {error}");
        };
        field
    }

    #[tokio::test]
    async fn a5_a_value_outside_its_bounds_names_the_field_and_stores_nothing() {
        let (service, world, fleet) = service(operator());

        let title = service
            .create_announcement(identity("staff"), create(&"a".repeat(121), "body"))
            .await
            .expect_err("title");
        let body = service
            .create_announcement(identity("staff"), create("title", "   "))
            .await
            .expect_err("body");
        let link = service
            .create_announcement(
                identity("staff"),
                CreateAnnouncementCommand {
                    link: Some("http://insecure.test".to_string()),
                    ..create("title", "body")
                },
            )
            .await
            .expect_err("link");

        assert_eq!(field_of(title), "title");
        assert_eq!(field_of(body), "body");
        assert_eq!(field_of(link), "link");
        assert!(world.stored().is_empty());
        assert!(fleet.entries().is_empty());
    }

    #[tokio::test]
    async fn a5_an_invalid_edit_changes_nothing() {
        let (service, world, fleet) = service(operator());
        let created = service
            .create_announcement(identity("staff"), create("title", "body"))
            .await
            .expect("created");

        let refused = service
            .update_announcement(
                identity("staff"),
                created.id,
                UpdateAnnouncementCommand {
                    title: Some("fine".to_string()),
                    body: Some("x".repeat(2001)),
                    link: None,
                },
            )
            .await
            .expect_err("body");

        assert_eq!(field_of(refused), "body");
        assert_eq!(world.stored(), vec![created]);
        assert_eq!(fleet.entries().len(), 1);
    }

    #[tokio::test]
    async fn a6_publishing_twice_conflicts_and_keeps_the_first_date() {
        let (service, world, fleet) = service(operator());
        let first = published(&service, "news").await;

        let again = service
            .publish_announcement(identity("staff"), first.id)
            .await
            .expect_err("already published");

        assert!(matches!(
            again,
            CoreError::Announcement(AnnouncementError::AlreadyPublished { .. })
        ));
        assert_eq!(world.stored()[0].published_at, first.published_at);
        assert_eq!(fleet.entries().len(), 2);
    }

    #[tokio::test]
    async fn editing_never_touches_the_publication_date_or_the_status() {
        let (service, world, _) = service(operator());
        let first = published(&service, "news").await;

        service
            .update_announcement(
                identity("staff"),
                first.id,
                UpdateAnnouncementCommand {
                    body: Some("new body".to_string()),
                    ..Default::default()
                },
            )
            .await
            .expect("edited");

        let stored = &world.stored()[0];
        assert_eq!(stored.published_at, first.published_at);
        assert_eq!(stored.status, AnnouncementStatus::Published);
        assert_eq!(stored.body.as_str(), "new body");
    }

    #[tokio::test]
    async fn an_absent_link_is_kept_and_a_null_link_clears_it() {
        let (service, _, _) = service(operator());
        let created = service
            .create_announcement(
                identity("staff"),
                CreateAnnouncementCommand {
                    link: Some("https://autharie.fr/docs".to_string()),
                    ..create("title", "body")
                },
            )
            .await
            .expect("created");

        let kept = service
            .update_announcement(
                identity("staff"),
                created.id,
                UpdateAnnouncementCommand {
                    title: Some("renamed".to_string()),
                    ..Default::default()
                },
            )
            .await
            .expect("edited");
        let cleared = service
            .update_announcement(
                identity("staff"),
                created.id,
                UpdateAnnouncementCommand {
                    link: Some(None),
                    ..Default::default()
                },
            )
            .await
            .expect("edited");

        assert_eq!(
            kept.link.as_ref().map(AnnouncementLink::as_str),
            Some("https://autharie.fr/docs")
        );
        assert!(cleared.link.is_none());
    }

    #[tokio::test]
    async fn an_unknown_id_is_not_found_on_every_write() {
        let (service, _, fleet) = service(operator());
        let unknown = AnnouncementId(generate_uuid_v7());

        let refusals = [
            service
                .update_announcement(
                    identity("staff"),
                    unknown,
                    UpdateAnnouncementCommand::default(),
                )
                .await
                .map(|_| ()),
            service
                .publish_announcement(identity("staff"), unknown)
                .await
                .map(|_| ()),
            service
                .delete_announcement(identity("staff"), unknown)
                .await,
        ];

        for refused in refusals {
            assert!(matches!(
                refused,
                Err(CoreError::Announcement(AnnouncementError::NotFound { .. }))
            ));
        }
        assert!(fleet.entries().is_empty());
    }

    #[tokio::test]
    async fn a_draft_and_a_published_announcement_can_both_be_deleted() {
        let (service, world, _) = service(operator());
        let live = published(&service, "live").await;
        let draft = service
            .create_announcement(identity("staff"), create("draft", "body"))
            .await
            .expect("a draft");

        service
            .delete_announcement(identity("staff"), live.id)
            .await
            .expect("deleted");
        service
            .delete_announcement(identity("staff"), draft.id)
            .await
            .expect("deleted");

        assert!(world.stored().is_empty());
    }

    #[tokio::test]
    async fn a7_each_write_adds_one_entry_and_none_carries_the_body() {
        let (service, _, fleet) = service(operator());
        let secret_body = "a very particular sentence";
        let created = service
            .create_announcement(identity("staff"), create("title", secret_body))
            .await
            .expect("created");
        assert_eq!(fleet.entries().len(), 1);

        service
            .update_announcement(
                identity("staff"),
                created.id,
                UpdateAnnouncementCommand {
                    body: Some("another very particular sentence".to_string()),
                    ..Default::default()
                },
            )
            .await
            .expect("edited");
        assert_eq!(fleet.entries().len(), 2);

        service
            .publish_announcement(identity("staff"), created.id)
            .await
            .expect("published");
        assert_eq!(fleet.entries().len(), 3);

        service
            .delete_announcement(identity("staff"), created.id)
            .await
            .expect("deleted");

        let entries = fleet.entries();
        let actions: Vec<_> = entries.iter().map(|entry| entry.action).collect();
        assert_eq!(
            actions,
            vec![
                FleetAuditAction::AnnouncementCreated,
                FleetAuditAction::AnnouncementUpdated,
                FleetAuditAction::AnnouncementPublished,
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
}
