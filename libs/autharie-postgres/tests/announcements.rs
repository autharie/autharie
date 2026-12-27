use autharie_domain::{
    CoreError,
    announcements::{
        Action, ActionLabel, ActionTarget, Announcement, AnnouncementCategory, AnnouncementCursor,
        AnnouncementError, AnnouncementId, AnnouncementStats, AnnouncementTitle, Audience,
        ConsolePage, ImageKey, Point, Points, ports::AnnouncementRepository,
    },
    audit::fleet::{
        FleetActor, FleetAuditAction, FleetAuditEntry, FleetAuditEntryId, FleetTarget,
        ports::FleetAuditRepository,
    },
    organisation::OrganisationId,
    user::UserId,
};
use autharie_persistence::{SharedTx, in_scratch_tx, with_tx};
use autharie_postgres::{
    announcements::PostgresAnnouncementRepository, audit::PostgresFleetAuditRepository,
};
use chrono::{DateTime, Duration, SubsecRound, Utc};
use sqlx::{Connection, PgConnection};
use std::str::FromStr;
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

fn id(n: u128) -> AnnouncementId {
    AnnouncementId(Uuid::from_u128(n))
}

fn draft(n: u128, title: &str, created_at: DateTime<Utc>) -> Announcement {
    Announcement::draft(
        id(n),
        AnnouncementTitle::from_str(title).unwrap(),
        AnnouncementCategory::New,
        Points::try_from(vec![
            Point::parse("rocket", "A point", "a text\nover two lines").unwrap(),
        ])
        .unwrap(),
        created_at,
    )
}

fn live(n: u128, title: &str, published_at: DateTime<Utc>) -> Announcement {
    Announcement {
        published_at: Some(published_at),
        ..draft(n, title, published_at - Duration::hours(1))
    }
}

async fn execute(tx: &SharedTx<'_>, statement: &str, ids: &[Uuid]) -> Result<u64, CoreError> {
    let mut guard = tx.lock().await;
    let mut query = sqlx::query(statement);
    for id in ids {
        query = query.bind(*id);
    }

    Ok(query
        .execute(&mut ***guard)
        .await
        .map_err(map_err)?
        .rows_affected())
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

async fn an_organisation(tx: &SharedTx<'_>) -> Result<OrganisationId, CoreError> {
    let owner = a_user(tx, now() - Duration::days(30)).await?;
    let organisation = Uuid::new_v4();
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, \
          max_storage_gb, created_at, updated_at) \
         VALUES ($1, 'announcements', $2, $3, 'active', 'free', 5, 5, 5, now(), now())",
    )
    .bind(organisation)
    .bind(organisation.to_string())
    .bind(owner.0)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;

    Ok(OrganisationId(organisation))
}

async fn a_member_of(tx: &SharedTx<'_>, organisation: OrganisationId) -> Result<UserId, CoreError> {
    let user = a_user(tx, now() - Duration::days(30)).await?;
    execute(
        tx,
        "INSERT INTO members (id, user_id, organisation_id) VALUES ($1, $2, $3)",
        &[Uuid::new_v4(), user.0, organisation.0],
    )
    .await?;

    Ok(user)
}

async fn nothing_written(tx: &SharedTx<'_>) -> Result<(), CoreError> {
    execute(tx, "DELETE FROM announcements", &[])
        .await
        .map(drop)
}

async fn reads(tx: &SharedTx<'_>) -> Result<i64, CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query_scalar("SELECT count(*) FROM announcement_reads")
        .fetch_one(&mut ***guard)
        .await
        .map_err(map_err)
}

async fn reaching(
    announcements: &PostgresAnnouncementRepository<'_>,
    user: UserId,
    at: DateTime<Utc>,
) -> Result<Vec<String>, CoreError> {
    Ok(announcements
        .list_reaching(user, at, None, 50)
        .await?
        .announcements
        .iter()
        .map(|a| a.title.as_str().to_string())
        .collect())
}

async fn unread(
    announcements: &PostgresAnnouncementRepository<'_>,
    user: UserId,
    at: DateTime<Utc>,
) -> Result<u64, CoreError> {
    Ok(announcements.unread(user, at).await?.count)
}

#[tokio::test]
async fn an_announcement_round_trips_with_everything_it_holds() {
    let (pool, _serial) = pool_or_skip!();

    let result: Result<(Announcement, Option<Announcement>), CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            let organisation = an_organisation(&tx).await?;
            let announcements = PostgresAnnouncementRepository::new(&tx);
            let written = Announcement {
                category: AnnouncementCategory::Maintenance,
                important: true,
                image: Some(ImageKey::generate()),
                points: Points::try_from(vec![
                    Point::parse("shield", "First", "one\ntwo").unwrap(),
                    Point::parse("bolt", "Second", "<b>kept as text</b>").unwrap(),
                ])
                .unwrap(),
                action: Some(Action {
                    label: ActionLabel::from_str("Open backups").unwrap(),
                    target: ActionTarget::Page(
                        ConsolePage::from_str("deployment.backups").unwrap(),
                    ),
                }),
                audience: Audience::organisations([organisation]).unwrap(),
                published_at: Some(now() + Duration::hours(1)),
                expires_at: Some(now() + Duration::hours(2)),
                ..draft(1, "Hello", now())
            };
            announcements.insert(&written).await?;

            Ok((
                written.clone(),
                announcements.find_for_update(written.id).await?,
            ))
        })
        .await;

    let (written, found) = result.expect("the transaction");
    assert_eq!(found, Some(written));
}

#[tokio::test]
async fn an_update_sets_replaces_and_clears_the_image_key() {
    let (pool, _serial) = pool_or_skip!();

    type WrittenAndFound = (Option<ImageKey>, Option<ImageKey>);
    let result: Result<Vec<WrittenAndFound>, CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            let announcements = PostgresAnnouncementRepository::new(&tx);
            let mut written = draft(1, "Hello", now());
            announcements.insert(&written).await?;

            let mut seen = Vec::new();
            for image in [Some(ImageKey::generate()), Some(ImageKey::generate()), None] {
                written.image = image.clone();
                announcements.update(&written).await?;
                let found = announcements.find_for_update(written.id).await?;
                seen.push((image, found.and_then(|found| found.image)));
            }

            Ok(seen)
        })
        .await;

    for (written, found) in result.expect("the transaction") {
        assert_eq!(found, written);
    }
}

#[tokio::test]
async fn an_unknown_id_is_absent() {
    let (pool, _serial) = pool_or_skip!();

    let found: Result<Option<Announcement>, CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            PostgresAnnouncementRepository::new(&tx)
                .find_for_update(AnnouncementId(Uuid::new_v4()))
                .await
        })
        .await;

    assert!(found.expect("the transaction").is_none());
}

#[tokio::test]
async fn an_update_rewrites_the_content_the_dates_and_the_audience() {
    let (pool, _serial) = pool_or_skip!();

    let result: Result<(Announcement, Option<Announcement>), CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            let first = an_organisation(&tx).await?;
            let second = an_organisation(&tx).await?;
            let announcements = PostgresAnnouncementRepository::new(&tx);
            let written = Announcement {
                audience: Audience::organisations([first]).unwrap(),
                ..draft(1, "before", now())
            };
            announcements.insert(&written).await?;

            let edited = Announcement {
                title: AnnouncementTitle::from_str("after").unwrap(),
                category: AnnouncementCategory::Fix,
                audience: Audience::organisations([second]).unwrap(),
                published_at: Some(now()),
                expires_at: Some(now() + Duration::days(1)),
                updated_at: now(),
                ..written
            };
            announcements.update(&edited).await?;

            Ok((
                edited.clone(),
                announcements.find_for_update(edited.id).await?,
            ))
        })
        .await;

    let (edited, found) = result.expect("the transaction");
    assert_eq!(found, Some(edited));
}

#[tokio::test]
async fn spec_ann2_1_an_announcement_for_an_organisation_reaches_only_its_members() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();

    let result: Result<[(Vec<String>, u64); 2], CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            nothing_written(&tx).await?;
            let a = an_organisation(&tx).await?;
            let b = an_organisation(&tx).await?;
            let member_of_a = a_member_of(&tx, a).await?;
            let member_of_b = a_member_of(&tx, b).await?;
            let announcements = PostgresAnnouncementRepository::new(&tx);
            announcements
                .insert(&Announcement {
                    audience: Audience::organisations([a]).unwrap(),
                    ..live(1, "for a", at - Duration::minutes(5))
                })
                .await?;
            announcements
                .insert(&live(2, "for everyone", at - Duration::minutes(10)))
                .await?;

            Ok([
                (
                    reaching(&announcements, member_of_a, at).await?,
                    unread(&announcements, member_of_a, at).await?,
                ),
                (
                    reaching(&announcements, member_of_b, at).await?,
                    unread(&announcements, member_of_b, at).await?,
                ),
            ])
        })
        .await;

    let [in_a, in_b] = result.expect("the transaction");
    assert_eq!(
        in_a,
        (vec!["for a".to_string(), "for everyone".to_string()], 2)
    );
    assert_eq!(in_b, (vec!["for everyone".to_string()], 1));
}

#[tokio::test]
async fn spec_ann2_2_a_scheduled_announcement_appears_at_its_date_and_not_a_second_before() {
    let (pool, _serial) = pool_or_skip!();
    let at = now() + Duration::hours(1);

    let result: Result<[(Vec<String>, u64); 2], CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            nothing_written(&tx).await?;
            let reader = a_user(&tx, now() - Duration::days(1)).await?;
            let announcements = PostgresAnnouncementRepository::new(&tx);
            announcements.insert(&live(1, "later", at)).await?;
            let before = at - Duration::seconds(1);

            Ok([
                (
                    reaching(&announcements, reader, before).await?,
                    unread(&announcements, reader, before).await?,
                ),
                (
                    reaching(&announcements, reader, at).await?,
                    unread(&announcements, reader, at).await?,
                ),
            ])
        })
        .await;

    let [before, on_time] = result.expect("the transaction");
    assert_eq!(before, (Vec::new(), 0));
    assert_eq!(on_time, (vec!["later".to_string()], 1));
}

#[tokio::test]
async fn spec_ann2_3_an_announcement_is_gone_at_its_end_date() {
    let (pool, _serial) = pool_or_skip!();
    let end = now() + Duration::hours(1);

    let result: Result<[(Vec<String>, u64, bool); 2], CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            nothing_written(&tx).await?;
            let reader = a_user(&tx, now() - Duration::days(1)).await?;
            let announcements = PostgresAnnouncementRepository::new(&tx);
            announcements
                .insert(&Announcement {
                    important: true,
                    expires_at: Some(end),
                    ..live(1, "ending", now() - Duration::minutes(5))
                })
                .await?;
            let before = end - Duration::seconds(1);

            Ok([
                (
                    reaching(&announcements, reader, before).await?,
                    unread(&announcements, reader, before).await?,
                    announcements
                        .unread(reader, before)
                        .await?
                        .important
                        .is_some(),
                ),
                (
                    reaching(&announcements, reader, end).await?,
                    unread(&announcements, reader, end).await?,
                    announcements.unread(reader, end).await?.important.is_some(),
                ),
            ])
        })
        .await;

    let [before, at_the_end] = result.expect("the transaction");
    assert_eq!(before, (vec!["ending".to_string()], 1, true));
    assert_eq!(at_the_end, (Vec::new(), 0, false));
}

#[tokio::test]
async fn spec_ann2_4_an_audience_that_lost_its_organisations_reaches_nobody() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();

    type Reached = (Vec<String>, Vec<String>, Vec<Audience>);
    let result: Result<Reached, CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        nothing_written(&tx).await?;
        let removed = an_organisation(&tx).await?;
        let archived = an_organisation(&tx).await?;
        let outsider = a_user(&tx, at - Duration::days(1)).await?;
        let member = a_member_of(&tx, archived).await?;
        let announcements = PostgresAnnouncementRepository::new(&tx);
        announcements
            .insert(&Announcement {
                audience: Audience::organisations([removed]).unwrap(),
                ..live(1, "for the removed", at - Duration::minutes(5))
            })
            .await?;
        announcements
            .insert(&Announcement {
                audience: Audience::organisations([archived]).unwrap(),
                ..live(2, "for the archived", at - Duration::minutes(5))
            })
            .await?;

        execute(&tx, "DELETE FROM organisations WHERE id = $1", &[removed.0]).await?;
        execute(
            &tx,
            "UPDATE organisations SET deleted_at = now() WHERE id = $1",
            &[archived.0],
        )
        .await?;

        let mut audiences = Vec::new();
        for n in [1, 2] {
            audiences.extend(
                announcements
                    .find_for_update(id(n))
                    .await?
                    .map(|announcement| announcement.audience),
            );
        }

        Ok((
            reaching(&announcements, outsider, at).await?,
            reaching(&announcements, member, at).await?,
            audiences,
        ))
    })
    .await;

    let (outsider, member, audiences) = result.expect("the transaction");
    assert!(outsider.is_empty());
    assert!(member.is_empty());
    assert_eq!(audiences[0], Audience::Organisations(Vec::new()));
    assert_eq!(audiences[1].kind(), "organisations");
}

#[tokio::test]
async fn spec_ann2_5_a_read_survives_unpublishing_editing_and_republishing() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();

    let result: Result<(Vec<String>, u64, u64, AnnouncementStats), CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            nothing_written(&tx).await?;
            let reader = a_user(&tx, at - Duration::days(1)).await?;
            let other = a_user(&tx, at - Duration::days(1)).await?;
            let announcements = PostgresAnnouncementRepository::new(&tx);
            let news = live(1, "news", at - Duration::minutes(10));
            announcements.insert(&news).await?;
            announcements.record_reads(reader, at).await?;

            let unpublished = Announcement {
                published_at: None,
                ..news
            };
            announcements.update(&unpublished).await?;
            let while_unpublished = reaching(&announcements, reader, at).await?;
            announcements
                .update(&Announcement {
                    title: AnnouncementTitle::from_str("news, corrected").unwrap(),
                    published_at: Some(at),
                    ..unpublished
                })
                .await?;

            Ok((
                while_unpublished,
                unread(&announcements, reader, at).await?,
                unread(&announcements, other, at).await?,
                announcements.stats(id(1)).await?,
            ))
        })
        .await;

    let (while_unpublished, reader, other, stats) = result.expect("the transaction");
    assert!(while_unpublished.is_empty());
    assert_eq!(reader, 0);
    assert_eq!(other, 1);
    assert_eq!(
        stats,
        AnnouncementStats {
            views: 1,
            clicks: 0
        }
    );
}

#[tokio::test]
async fn spec_ann2_6_the_newest_unread_important_announcement_is_handed_out_until_it_is_read() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();

    let result: Result<[(u64, Option<String>); 3], CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            nothing_written(&tx).await?;
            let reader = a_user(&tx, at - Duration::days(1)).await?;
            let announcements = PostgresAnnouncementRepository::new(&tx);
            announcements
                .insert(&live(1, "ordinary", at - Duration::minutes(1)))
                .await?;
            for (n, title, minutes) in [(2, "older important", 30), (3, "newer important", 20)] {
                announcements
                    .insert(&Announcement {
                        important: true,
                        ..live(n, title, at - Duration::minutes(minutes))
                    })
                    .await?;
            }

            let mut seen = Vec::new();
            for read in [None, Some(3), Some(2)] {
                if let Some(n) = read {
                    assert!(announcements.record_read(id(n), reader, at).await?);
                }
                let unread = announcements.unread(reader, at).await?;
                seen.push((
                    unread.count,
                    unread.important.map(|a| a.title.as_str().to_string()),
                ));
            }

            Ok([seen[0].clone(), seen[1].clone(), seen[2].clone()])
        })
        .await;

    assert_eq!(
        result.expect("the transaction"),
        [
            (3, Some("newer important".to_string())),
            (2, Some("older important".to_string())),
            (1, None),
        ]
    );
}

#[tokio::test]
async fn spec_ann2_7_views_count_readers_and_clicks_count_those_who_pressed_the_button() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();

    let result: Result<(AnnouncementStats, AnnouncementStats, i64, u64), CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            nothing_written(&tx).await?;
            let one = a_user(&tx, at - Duration::days(1)).await?;
            let two = a_user(&tx, at - Duration::days(1)).await?;
            let announcements = PostgresAnnouncementRepository::new(&tx);
            announcements
                .insert(&live(1, "news", at - Duration::minutes(5)))
                .await?;
            announcements
                .insert(&live(2, "unread", at - Duration::minutes(5)))
                .await?;

            announcements.record_read(id(1), one, at).await?;
            announcements.record_read(id(1), one, at).await?;
            announcements.record_click(id(1), two, at).await?;
            announcements
                .record_click(id(1), two, at + Duration::minutes(1))
                .await?;
            announcements.record_click(id(1), one, at).await?;

            let first_click_kept = {
                let mut guard = tx.lock().await;
                sqlx::query_scalar::<_, i64>(
                    "SELECT count(*) FROM announcement_reads \
                     WHERE user_id = $1 AND clicked_at = $2 AND seen_at = $2",
                )
                .bind(two.0)
                .bind(at)
                .fetch_one(&mut ***guard)
                .await
                .map_err(map_err)?
            };
            let listed = announcements.list_all(None, 50).await?.announcements;
            let of = |n: u128| {
                listed
                    .iter()
                    .find(|reported| reported.announcement.id == id(n))
                    .map(|reported| reported.stats)
                    .expect("listed")
            };

            Ok((
                of(1),
                of(2),
                first_click_kept,
                unread(&announcements, two, at).await?,
            ))
        })
        .await;

    let (news, untouched, first_click_kept, still_unread) = result.expect("the transaction");
    assert_eq!(
        news,
        AnnouncementStats {
            views: 2,
            clicks: 2
        }
    );
    assert_eq!(untouched, AnnouncementStats::default());
    assert_eq!(first_click_kept, 1);
    assert_eq!(still_unread, 1);
}

#[tokio::test]
async fn spec_ann2_12_nothing_is_recorded_for_an_announcement_that_does_not_reach_the_caller() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();

    let result: Result<(Vec<bool>, i64), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        nothing_written(&tx).await?;
        let a = an_organisation(&tx).await?;
        let outsider = a_user(&tx, at - Duration::days(1)).await?;
        let announcements = PostgresAnnouncementRepository::new(&tx);
        announcements
            .insert(&Announcement {
                audience: Audience::organisations([a]).unwrap(),
                ..live(1, "for a", at - Duration::minutes(5))
            })
            .await?;
        announcements.insert(&draft(2, "draft", at)).await?;
        announcements
            .insert(&live(3, "scheduled", at + Duration::hours(1)))
            .await?;
        announcements
            .insert(&Announcement {
                expires_at: Some(at),
                ..live(4, "expired", at - Duration::hours(1))
            })
            .await?;

        let mut recorded = Vec::new();
        for n in [1, 2, 3, 4, 404] {
            recorded.push(announcements.record_read(id(n), outsider, at).await?);
            recorded.push(announcements.record_click(id(n), outsider, at).await?);
        }
        announcements.record_reads(outsider, at).await?;

        Ok((recorded, reads(&tx).await?))
    })
    .await;

    let (recorded, stored) = result.expect("the transaction");
    assert_eq!(recorded, vec![false; 10]);
    assert_eq!(stored, 0);
}

#[tokio::test]
async fn opening_the_panel_reads_everything_that_reaches_the_caller_and_nothing_else() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();

    let result: Result<(u64, u64, i64), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        nothing_written(&tx).await?;
        let reader = a_user(&tx, at - Duration::days(1)).await?;
        let announcements = PostgresAnnouncementRepository::new(&tx);
        announcements
            .insert(&live(1, "first", at - Duration::minutes(5)))
            .await?;
        announcements
            .insert(&live(2, "second", at - Duration::minutes(4)))
            .await?;
        announcements
            .insert(&live(3, "scheduled", at + Duration::hours(1)))
            .await?;

        let before = unread(&announcements, reader, at).await?;
        announcements.record_reads(reader, at).await?;
        announcements.record_reads(reader, at).await?;

        Ok((
            before,
            unread(&announcements, reader, at).await?,
            reads(&tx).await?,
        ))
    })
    .await;

    assert_eq!(result.expect("the transaction"), (2, 0, 2));
}

#[tokio::test]
async fn an_announcement_published_before_the_account_existed_is_listed_but_not_unread() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();

    let result: Result<(Vec<String>, u64), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        nothing_written(&tx).await?;
        let newcomer = a_user(&tx, at - Duration::minutes(1)).await?;
        let announcements = PostgresAnnouncementRepository::new(&tx);
        announcements
            .insert(&live(1, "old news", at - Duration::hours(1)))
            .await?;

        Ok((
            reaching(&announcements, newcomer, at).await?,
            unread(&announcements, newcomer, at).await?,
        ))
    })
    .await;

    assert_eq!(
        result.expect("the transaction"),
        (vec!["old news".to_string()], 0)
    );
}

#[tokio::test]
async fn the_reader_list_pages_newest_publication_first_without_gaps_or_repeats() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();

    let pages: Result<Vec<(Vec<String>, bool)>, CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            nothing_written(&tx).await?;
            let reader = a_user(&tx, at - Duration::days(2)).await?;
            let announcements = PostgresAnnouncementRepository::new(&tx);
            let base = at - Duration::days(1);
            for n in 1..=5u128 {
                announcements
                    .insert(&live(n, &format!("n{n}"), base + Duration::hours(n as i64)))
                    .await?;
            }
            announcements
                .insert(&live(6, "tie", base + Duration::hours(5)))
                .await?;

            let mut pages = Vec::new();
            let mut cursor: Option<AnnouncementCursor> = None;
            loop {
                let page = announcements
                    .list_reaching(reader, at, cursor.as_ref(), 2)
                    .await?;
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
    let flat: Vec<&str> = pages
        .iter()
        .flat_map(|(titles, _)| titles.iter().map(String::as_str))
        .collect();
    assert_eq!(flat, ["tie", "n5", "n4", "n3", "n2", "n1"]);
    assert_eq!(
        pages.iter().map(|(_, more)| *more).collect::<Vec<_>>(),
        [true, true, false]
    );
}

#[tokio::test]
async fn the_staff_list_holds_every_state_newest_creation_first_and_pages() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();

    let pages: Result<Vec<Vec<String>>, CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        nothing_written(&tx).await?;
        let announcements = PostgresAnnouncementRepository::new(&tx);
        announcements
            .insert(&draft(1, "draft", at - Duration::hours(4)))
            .await?;
        announcements
            .insert(&Announcement {
                published_at: Some(at + Duration::hours(1)),
                ..draft(2, "scheduled", at - Duration::hours(3))
            })
            .await?;
        announcements
            .insert(&Announcement {
                published_at: Some(at - Duration::hours(1)),
                expires_at: Some(at - Duration::minutes(1)),
                ..draft(3, "expired", at - Duration::hours(2))
            })
            .await?;

        let mut pages = Vec::new();
        let mut cursor: Option<AnnouncementCursor> = None;
        loop {
            let page = announcements.list_all(cursor.as_ref(), 2).await?;
            pages.push(
                page.announcements
                    .iter()
                    .map(|reported| reported.announcement.title.as_str().to_string())
                    .collect(),
            );
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }

        Ok(pages)
    })
    .await;

    assert_eq!(
        pages.expect("the transaction"),
        [vec!["expired", "scheduled"], vec!["draft"]]
    );
}

#[tokio::test]
async fn a_cursor_nobody_issued_is_refused_naming_the_field() {
    let (pool, _serial) = pool_or_skip!();

    let refused: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        PostgresAnnouncementRepository::new(&tx)
            .list_all(Some(&AnnouncementCursor::new("not a cursor")), 10)
            .await
            .map(drop)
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
async fn an_organisation_that_is_absent_or_archived_is_unknown() {
    let (pool, _serial) = pool_or_skip!();
    let absent = OrganisationId(Uuid::new_v4());

    let result: Result<(Vec<OrganisationId>, OrganisationId), CoreError> =
        in_scratch_tx(&pool, map_err, async |tx| {
            let known = an_organisation(&tx).await?;
            let archived = an_organisation(&tx).await?;
            execute(
                &tx,
                "UPDATE organisations SET deleted_at = now() WHERE id = $1",
                &[archived.0],
            )
            .await?;

            Ok((
                PostgresAnnouncementRepository::new(&tx)
                    .unknown_organisations(&[known, absent, archived])
                    .await?,
                archived,
            ))
        })
        .await;

    let (unknown, archived) = result.expect("the transaction");
    assert_eq!(unknown.len(), 2);
    assert!(unknown.contains(&absent));
    assert!(unknown.contains(&archived));
}

#[tokio::test]
async fn deleting_an_announcement_or_a_reader_takes_the_reads_along() {
    let (pool, _serial) = pool_or_skip!();
    let at = now();

    let result: Result<[i64; 3], CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        nothing_written(&tx).await?;
        let leaving = a_user(&tx, at - Duration::days(1)).await?;
        let staying = a_user(&tx, at - Duration::days(1)).await?;
        let announcements = PostgresAnnouncementRepository::new(&tx);
        announcements
            .insert(&live(1, "kept", at - Duration::minutes(5)))
            .await?;
        announcements
            .insert(&live(2, "deleted", at - Duration::minutes(5)))
            .await?;
        announcements.record_reads(leaving, at).await?;
        announcements.record_reads(staying, at).await?;
        let all = reads(&tx).await?;

        assert!(announcements.delete(id(2)).await?);
        assert!(!announcements.delete(id(2)).await?);
        let after_the_announcement = reads(&tx).await?;
        execute(&tx, "DELETE FROM users WHERE id = $1", &[leaving.0]).await?;

        Ok([all, after_the_announcement, reads(&tx).await?])
    })
    .await;

    assert_eq!(result.expect("the transaction"), [4, 2, 1]);
}

async fn the_table_refuses(columns: &str, values: &str) -> Option<bool> {
    let pool = pool().await?;
    let statement = format!(
        "INSERT INTO announcements (id, title, created_at, updated_at, {columns}) \
         VALUES ($1, 't', now(), now(), {values})"
    );

    let refused: Result<bool, CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let mut guard = tx.lock().await;
        Ok(sqlx::query(&statement)
            .bind(Uuid::new_v4())
            .execute(&mut ***guard)
            .await
            .is_err())
    })
    .await;

    Some(refused.expect("the transaction"))
}

const ONE_POINT: &str = r#"'[{"icon":"star","title":"p","text":"t"}]'"#;

#[tokio::test]
async fn the_table_accepts_a_well_formed_row_and_refuses_what_the_domain_would() {
    let Some(accepted) = the_table_refuses(
        "category, audience, points",
        &format!("'new', 'everyone', {ONE_POINT}"),
    )
    .await
    else {
        return;
    };
    assert!(!accepted);
    assert_eq!(
        the_table_refuses(
            "category, audience, points, image_key",
            &format!("'new', 'everyone', {ONE_POINT}, '0123456789abcdef0123456789abcdef'"),
        )
        .await,
        Some(false)
    );

    let seven = format!(
        "'[{}]'",
        [r#"{"icon":"star","title":"p","text":"t"}"#; 7].join(",")
    );
    for (columns, values) in [
        (
            "category, audience, points",
            format!("'urgent', 'everyone', {ONE_POINT}"),
        ),
        (
            "category, audience, points",
            format!("'new', 'plan', {ONE_POINT}"),
        ),
        (
            "category, audience, points",
            "'new', 'everyone', '[]'".to_string(),
        ),
        (
            "category, audience, points",
            format!("'new', 'everyone', {seven}"),
        ),
        (
            "category, audience, points",
            "'new', 'everyone', '{}'".to_string(),
        ),
        (
            "category, audience, points, published_at, expires_at",
            format!("'new', 'everyone', {ONE_POINT}, now(), now() - interval '1 second'"),
        ),
        (
            "category, audience, points, image_key",
            format!("'new', 'everyone', {ONE_POINT}, '../backups/archive.tar'"),
        ),
        (
            "category, audience, points, image_key",
            format!("'new', 'everyone', {ONE_POINT}, '0123456789ABCDEF0123456789ABCDEF'"),
        ),
    ] {
        assert_eq!(
            the_table_refuses(columns, &values).await,
            Some(true),
            "{values}"
        );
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
            agent: None,
        },
        FleetAuditAction::AnnouncementScheduled,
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
    assert_eq!(found.action, FleetAuditAction::AnnouncementScheduled);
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
