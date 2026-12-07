use autharie_domain::{
    CoreError,
    announcements::{
        Announcement, AnnouncementBody, AnnouncementCursor, AnnouncementError, AnnouncementId,
        AnnouncementLink, AnnouncementStatus, AnnouncementTitle, ports::AnnouncementRepository,
    },
    audit::fleet::{
        FleetActor, FleetAuditAction, FleetAuditEntry, FleetAuditEntryId, FleetTarget,
        ports::FleetAuditRepository,
    },
    user::UserId,
};
use autharie_persistence::{SharedTx, in_scratch_tx, with_tx};
use autharie_postgres::{
    announcements::PostgresAnnouncementRepository, audit::PostgresFleetAuditRepository,
};
use chrono::{DateTime, Duration, SubsecRound, Utc};
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

mod support;
use support::pool;

const SERIAL_LOCK: i64 = 7_207_120_701;

async fn serial() -> PgConnection {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL was checked by pool()");
    let mut connection = PgConnection::connect(&url).await.expect("a connection");
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(SERIAL_LOCK)
        .execute(&mut connection)
        .await
        .expect("the lock");

    connection
}

macro_rules! pool_or_skip {
    () => {{
        let Some(pool) = pool().await else {
            return;
        };
        (pool, serial().await)
    }};
}

fn now() -> DateTime<Utc> {
    Utc::now().trunc_subsecs(6)
}

fn map_err(e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: e.to_string(),
    }
}

fn draft(id: u128, title: &str, created_at: DateTime<Utc>) -> Announcement {
    Announcement::draft(
        AnnouncementId(Uuid::from_u128(id)),
        AnnouncementTitle::try_from(title).unwrap(),
        AnnouncementBody::try_from("a body\nover two lines").unwrap(),
        None,
        created_at,
    )
}

async fn a_user(tx: &SharedTx<'_>, created_at: DateTime<Utc>) -> Result<UserId, CoreError> {
    let id = Uuid::new_v4();
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO users (id, email, name, sub, created_at, updated_at) \
         VALUES ($1, $2, 'reader', $3, $4, $4)",
    )
    .bind(id)
    .bind(format!("{id}@announcements.test"))
    .bind(id.to_string())
    .bind(created_at)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;

    Ok(UserId(id))
}

async fn nothing_published(tx: &SharedTx<'_>) -> Result<(), CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query("DELETE FROM announcements")
        .execute(&mut ***guard)
        .await
        .map_err(map_err)?;

    Ok(())
}

async fn publish(
    announcements: &PostgresAnnouncementRepository<'_>,
    id: u128,
    title: &str,
    created_at: DateTime<Utc>,
    published_at: DateTime<Utc>,
) -> Result<(), CoreError> {
    announcements.insert(&draft(id, title, created_at)).await?;
    announcements
        .publish(AnnouncementId(Uuid::from_u128(id)), published_at)
        .await?;

    Ok(())
}

fn titles(announcements: &[Announcement]) -> Vec<&str> {
    announcements.iter().map(|a| a.title.as_str()).collect()
}

#[tokio::test]
async fn an_announcement_round_trips_with_its_line_breaks_and_link() {
    let (pool, _serial) = pool_or_skip!();

    let found: Result<Option<Announcement>, CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            let announcements = PostgresAnnouncementRepository::new(&tx);
            let mut written = draft(1, "Hello", now());
            written.link = Some(AnnouncementLink::try_from("https://autharie.fr/docs").unwrap());
            announcements.insert(&written).await?;

            announcements.find(written.id).await
        })
        .await;

    let found = found.expect("the transaction").expect("stored");
    assert_eq!(found.title.as_str(), "Hello");
    assert_eq!(found.body.as_str(), "a body\nover two lines");
    assert_eq!(
        found.link.as_ref().map(AnnouncementLink::as_str),
        Some("https://autharie.fr/docs")
    );
    assert_eq!(found.status, AnnouncementStatus::Draft);
    assert!(found.published_at.is_none());
}

#[tokio::test]
async fn an_unknown_id_is_absent() {
    let (pool, _serial) = pool_or_skip!();

    let found: Result<Option<Announcement>, CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            PostgresAnnouncementRepository::new(&tx)
                .find(AnnouncementId(Uuid::new_v4()))
                .await
        })
        .await;

    assert!(found.expect("the transaction").is_none());
}

#[tokio::test]
async fn the_published_list_hides_drafts_and_runs_newest_publication_first() {
    let (pool, _serial) = pool_or_skip!();
    let base = now() - Duration::days(1);

    let listed: Result<Vec<Announcement>, CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        nothing_published(&tx).await?;
        let announcements = PostgresAnnouncementRepository::new(&tx);
        publish(&announcements, 1, "oldest", base, base + Duration::hours(3)).await?;
        publish(&announcements, 2, "newest", base, base + Duration::hours(5)).await?;
        publish(&announcements, 3, "middle", base, base + Duration::hours(4)).await?;
        announcements
            .insert(&draft(4, "hidden", base + Duration::hours(9)))
            .await?;

        Ok(announcements.list_published(None, 50).await?.announcements)
    })
    .await;

    assert_eq!(
        titles(&listed.expect("the transaction")),
        ["newest", "middle", "oldest"]
    );
}

#[tokio::test]
async fn the_published_list_pages_by_cursor_without_gaps_or_repeats() {
    let (pool, _serial) = pool_or_skip!();
    let base = now() - Duration::days(1);

    let pages: Result<Vec<(Vec<String>, bool)>, CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            nothing_published(&tx).await?;
            let announcements = PostgresAnnouncementRepository::new(&tx);
            for n in 1..=5u128 {
                publish(
                    &announcements,
                    n,
                    &format!("n{n}"),
                    base,
                    base + Duration::hours(n as i64),
                )
                .await?;
            }
            publish(&announcements, 6, "tie", base, base + Duration::hours(5)).await?;

            let mut pages = Vec::new();
            let mut cursor: Option<AnnouncementCursor> = None;
            loop {
                let page = announcements.list_published(cursor.as_ref(), 2).await?;
                pages.push((
                    page.announcements
                        .iter()
                        .map(|a| a.title.as_str().to_string())
                        .collect(),
                    page.next_cursor.is_some(),
                ));
                match page.next_cursor {
                    Some(next) => cursor = Some(next),
                    None => break,
                }
            }
            Ok(pages)
        })
        .await;

    let pages = pages.expect("the transaction");
    assert_eq!(
        pages,
        vec![
            (vec!["tie".to_string(), "n5".to_string()], true),
            (vec!["n4".to_string(), "n3".to_string()], true),
            (vec!["n2".to_string(), "n1".to_string()], false),
        ]
    );
}

#[tokio::test]
async fn a_page_that_ends_exactly_on_the_last_row_has_no_cursor() {
    let (pool, _serial) = pool_or_skip!();
    let base = now() - Duration::days(1);

    let page: Result<bool, CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        nothing_published(&tx).await?;
        let announcements = PostgresAnnouncementRepository::new(&tx);
        publish(&announcements, 1, "a", base, base).await?;
        publish(&announcements, 2, "b", base, base + Duration::hours(1)).await?;

        Ok(announcements
            .list_published(None, 2)
            .await?
            .next_cursor
            .is_none())
    })
    .await;

    assert!(page.expect("the transaction"));
}

#[tokio::test]
async fn the_staff_list_holds_drafts_and_runs_newest_creation_first() {
    let (pool, _serial) = pool_or_skip!();
    let base = now() - Duration::days(1);

    let pages: Result<(Vec<String>, Vec<String>), CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            nothing_published(&tx).await?;
            let announcements = PostgresAnnouncementRepository::new(&tx);
            publish(&announcements, 1, "first", base, base + Duration::hours(10)).await?;
            announcements
                .insert(&draft(2, "second", base + Duration::hours(1)))
                .await?;
            announcements
                .insert(&draft(3, "third", base + Duration::hours(2)))
                .await?;

            let first = announcements.list_all(None, 2).await?;
            let second = announcements
                .list_all(first.next_cursor.as_ref(), 2)
                .await?;
            let owned =
                |page: &[Announcement]| page.iter().map(|a| a.title.as_str().to_string()).collect();

            Ok((owned(&first.announcements), owned(&second.announcements)))
        })
        .await;

    let (first, second) = pages.expect("the transaction");
    assert_eq!(first, ["third", "second"]);
    assert_eq!(second, ["first"]);
}

#[tokio::test]
async fn a_cursor_nobody_issued_is_refused_naming_the_field() {
    let (pool, _serial) = pool_or_skip!();

    let refused: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        PostgresAnnouncementRepository::new(&tx)
            .list_published(Some(&AnnouncementCursor::new("nonsense")), 5)
            .await
            .map(|_| ())
    })
    .await;

    assert!(matches!(
        refused,
        Err(CoreError::Announcement(AnnouncementError::Invalid {
            field: "cursor",
            ..
        }))
    ));
}

#[tokio::test]
async fn publishing_moves_a_draft_once_and_keeps_the_first_date() {
    let (pool, _serial) = pool_or_skip!();
    let first = now() - Duration::hours(2);

    let outcome: Result<(bool, bool, Option<DateTime<Utc>>), CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            let announcements = PostgresAnnouncementRepository::new(&tx);
            let id = AnnouncementId(Uuid::from_u128(1));
            announcements.insert(&draft(1, "news", first)).await?;

            let once = announcements.publish(id, first).await?;
            let twice = announcements.publish(id, now()).await?;
            let kept = announcements.find(id).await?.and_then(|a| a.published_at);

            Ok((once, twice, kept))
        })
        .await;

    assert_eq!(
        outcome.expect("the transaction"),
        (true, false, Some(first))
    );
}

#[tokio::test]
async fn an_edit_never_touches_the_status_or_the_publication_date() {
    let (pool, _serial) = pool_or_skip!();
    let at = now() - Duration::hours(2);

    let outcome: Result<Announcement, CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let announcements = PostgresAnnouncementRepository::new(&tx);
        publish(&announcements, 1, "before", at, at).await?;

        let mut edited = draft(1, "after", at);
        edited.body = AnnouncementBody::try_from("rewritten").unwrap();
        edited.link = Some(AnnouncementLink::try_from("https://autharie.fr").unwrap());
        edited.updated_at = now();
        announcements.update_content(&edited).await?;

        announcements
            .find(edited.id)
            .await?
            .ok_or_else(|| CoreError::InternalError("vanished".to_string()))
    })
    .await;

    let found = outcome.expect("the transaction");
    assert_eq!(found.title.as_str(), "after");
    assert_eq!(found.body.as_str(), "rewritten");
    assert!(found.link.is_some());
    assert_eq!(found.status, AnnouncementStatus::Published);
    assert_eq!(found.published_at, Some(at));
}

#[tokio::test]
async fn deleting_works_in_either_status_and_reports_a_missing_row() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();

    let outcome: Result<(bool, bool, bool), CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            let announcements = PostgresAnnouncementRepository::new(&tx);
            publish(&announcements, 1, "live", at, at).await?;
            announcements.insert(&draft(2, "draft", at)).await?;

            Ok((
                announcements
                    .delete(AnnouncementId(Uuid::from_u128(1)))
                    .await?,
                announcements
                    .delete(AnnouncementId(Uuid::from_u128(2)))
                    .await?,
                announcements
                    .delete(AnnouncementId(Uuid::from_u128(2)))
                    .await?,
            ))
        })
        .await;

    assert_eq!(outcome.expect("the transaction"), (true, true, false));
}

#[tokio::test]
async fn unread_counts_what_was_published_since_the_user_last_looked() {
    let (pool, _serial) = pool_or_skip!();
    let base = now() - Duration::days(2);

    let counts: Result<[u64; 6], CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        nothing_published(&tx).await?;
        let announcements = PostgresAnnouncementRepository::new(&tx);
        let reader = a_user(&tx, base).await?;
        let other = a_user(&tx, base).await?;

        let before = announcements.unread_count(reader).await?;

        announcements
            .insert(&draft(1, "draft", base + Duration::hours(1)))
            .await?;
        let draft_only = announcements.unread_count(reader).await?;

        publish(&announcements, 2, "live", base, base + Duration::hours(2)).await?;
        let after_publish = announcements.unread_count(reader).await?;

        announcements
            .mark_seen(reader, base + Duration::hours(3))
            .await?;
        let after_seen = announcements.unread_count(reader).await?;
        let other_untouched = announcements.unread_count(other).await?;

        publish(&announcements, 3, "later", base, base + Duration::hours(4)).await?;
        let after_second = announcements.unread_count(reader).await?;

        Ok([
            before,
            draft_only,
            after_publish,
            after_seen + other_untouched * 10,
            after_second,
            announcements.unread_count(other).await?,
        ])
    })
    .await;

    assert_eq!(counts.expect("the transaction"), [0, 0, 1, 10, 1, 2]);
}

#[tokio::test]
async fn a_user_created_after_the_publication_has_nothing_unread() {
    let (pool, _serial) = pool_or_skip!();
    let base = now() - Duration::days(2);

    let counts: Result<(u64, u64), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        nothing_published(&tx).await?;
        let announcements = PostgresAnnouncementRepository::new(&tx);
        publish(&announcements, 1, "old", base, base + Duration::hours(1)).await?;

        let newcomer = a_user(&tx, base + Duration::hours(2)).await?;
        let veteran = a_user(&tx, base).await?;

        Ok((
            announcements.unread_count(newcomer).await?,
            announcements.unread_count(veteran).await?,
        ))
    })
    .await;

    assert_eq!(counts.expect("the transaction"), (0, 1));
}

#[tokio::test]
async fn editing_a_published_announcement_does_not_make_it_unread_again() {
    let (pool, _serial) = pool_or_skip!();
    let base = now() - Duration::days(2);

    let count: Result<u64, CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        nothing_published(&tx).await?;
        let announcements = PostgresAnnouncementRepository::new(&tx);
        let reader = a_user(&tx, base).await?;
        publish(&announcements, 1, "news", base, base + Duration::hours(1)).await?;
        announcements
            .mark_seen(reader, base + Duration::hours(2))
            .await?;

        let mut edited = draft(1, "news, fixed", base);
        edited.updated_at = base + Duration::hours(3);
        announcements.update_content(&edited).await?;

        announcements.unread_count(reader).await
    })
    .await;

    assert_eq!(count.expect("the transaction"), 0);
}

async fn the_table_refuses(status: &str) -> Option<bool> {
    let pool = pool().await?;

    let refused: Result<bool, CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let mut guard = tx.lock().await;
        Ok(sqlx::query(
            "INSERT INTO announcements (id, title, body, status, created_at, updated_at) \
             VALUES ($1, 't', 'b', $2, now(), now())",
        )
        .bind(Uuid::new_v4())
        .bind(status)
        .execute(&mut ***guard)
        .await
        .is_err())
    })
    .await;

    Some(refused.expect("the transaction"))
}

#[tokio::test]
async fn the_table_refuses_a_published_row_without_a_date() {
    if let Some(refused) = the_table_refuses("published").await {
        assert!(refused);
    }
}

#[tokio::test]
async fn the_table_refuses_an_unknown_status() {
    if let Some(refused) = the_table_refuses("archived").await {
        assert!(refused);
    }
}

#[tokio::test]
async fn an_announcement_entry_round_trips_in_the_fleet_trail() {
    let (pool, _serial) = pool_or_skip!();
    let target = FleetTarget::Announcement {
        id: AnnouncementId(Uuid::new_v4()),
    };
    let written = FleetAuditEntry::record(
        FleetAuditEntryId(Uuid::new_v4()),
        FleetActor::Operator {
            subject: format!("operator-{}", Uuid::new_v4()),
        },
        FleetAuditAction::AnnouncementPublished,
        target.clone(),
        None,
        now(),
    );

    let result = with_tx(&pool, map_err, async |tx| {
        let trail = PostgresFleetAuditRepository::new(&tx);
        trail.append(written.clone()).await?;
        trail.list(None, 200).await
    })
    .await;
    sqlx::query("DELETE FROM fleet_audit_log WHERE id = $1")
        .bind(written.id.0)
        .execute(&pool)
        .await
        .expect("cleanup");

    let batch = result.expect("committed");
    let found = batch
        .entries
        .iter()
        .find(|entry| entry.id == written.id)
        .expect("the entry");
    assert_eq!(found.target, target);
    assert_eq!(found.action, FleetAuditAction::AnnouncementPublished);
}

#[tokio::test]
async fn the_fleet_trail_refuses_an_entry_naming_an_announcement_and_something_else() {
    let (pool, _serial) = pool_or_skip!();

    let refused: Result<bool, CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let mut guard = tx.lock().await;
        Ok(sqlx::query(
            "INSERT INTO fleet_audit_log \
             (id, actor_type, action, target_feature, target_announcement_id, recorded_at) \
             VALUES ($1, 'system', 'announcement.deleted', 'customer_cloud', $2, now())",
        )
        .bind(Uuid::new_v4())
        .bind(Uuid::new_v4())
        .execute(&mut ***guard)
        .await
        .is_err())
    })
    .await;

    assert!(refused.expect("the transaction"));
}
