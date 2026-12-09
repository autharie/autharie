use std::fmt::Display;

use sqlx::{
    PgPool,
    migrate::Migrator,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use uuid::Uuid;

mod support;
use support::pool;

const BEFORE_V2: i64 = 20261214000001;

const V1_UNREAD: &str = "SELECT u.sub, count(a.id) FROM users u \
     LEFT JOIN announcements a ON a.status = 'published' \
      AND a.published_at > coalesce(u.announcements_seen_at, u.created_at) \
     GROUP BY u.sub ORDER BY u.sub";

const V2_UNREAD: &str = "SELECT u.sub, count(a.id) FROM users u \
     LEFT JOIN announcements a ON announcement_reaches(a, u.id, '2026-12-01') \
      AND a.published_at > u.created_at \
      AND NOT EXISTS (SELECT 1 FROM announcement_reads r \
                      WHERE r.announcement_id = a.id AND r.user_id = u.id) \
     GROUP BY u.sub ORDER BY u.sub";

type Unread = Vec<(String, i64)>;
type Migrated = (String, String, bool, String, i64, i64, i64, Option<String>);
type Reverted = (String, String, i64, Option<String>);

#[derive(Debug, PartialEq, Eq)]
struct Observed {
    unread_before: Unread,
    unread_after: Unread,
    migrated: Vec<Migrated>,
    reverted: Vec<Reverted>,
    seen_after_undo: Vec<(String, bool)>,
}

fn text(error: impl Display) -> String {
    error.to_string()
}

async fn insert_v1_rows(pool: &PgPool) -> Result<(), String> {
    for (sub, created_at, seen_at) in [
        ("opened-in-june", "2026-01-01", Some("2026-06-01")),
        ("never-opened", "2026-01-01", None),
        ("joined-in-july", "2026-07-01", None),
    ] {
        sqlx::query(
            "INSERT INTO users (id, email, name, sub, created_at, updated_at, announcements_seen_at) \
             VALUES ($1, $2, $3, $3, $4::timestamptz, $4::timestamptz, $5::timestamptz)",
        )
        .bind(Uuid::new_v4())
        .bind(format!("{sub}@migration.test"))
        .bind(sub)
        .bind(created_at)
        .bind(seen_at)
        .execute(pool)
        .await
        .map_err(text)?;
    }

    for (title, body, link, status, published_at) in [
        (
            "t".repeat(120),
            "b".repeat(2000),
            Some("https://autharie.fr/docs"),
            "published",
            Some("2026-05-01"),
        ),
        (
            "second".to_string(),
            "short".to_string(),
            None,
            "published",
            Some("2026-06-15"),
        ),
        ("draft".to_string(), "d".to_string(), None, "draft", None),
    ] {
        sqlx::query(
            "INSERT INTO announcements \
             (id, title, body, link, status, published_at, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $5, $6::timestamptz, '2026-04-01', '2026-04-01')",
        )
        .bind(Uuid::new_v4())
        .bind(title)
        .bind(body)
        .bind(link)
        .bind(status)
        .bind(published_at)
        .execute(pool)
        .await
        .map_err(text)?;
    }

    Ok(())
}

async fn walk(migrator: &Migrator, pool: &PgPool) -> Result<Observed, String> {
    migrator.run(pool).await.map_err(text)?;
    migrator.undo(pool, BEFORE_V2).await.map_err(text)?;
    insert_v1_rows(pool).await?;
    let unread_before = sqlx::query_as(V1_UNREAD)
        .fetch_all(pool)
        .await
        .map_err(text)?;

    migrator.run(pool).await.map_err(text)?;
    let unread_after = sqlx::query_as(V2_UNREAD)
        .fetch_all(pool)
        .await
        .map_err(text)?;
    let migrated = sqlx::query_as(
        "SELECT left(title, 6), category, important, audience, jsonb_array_length(points)::bigint, \
                char_length(points -> 0 ->> 'title')::bigint, \
                char_length(points -> 0 ->> 'text')::bigint, \
                action -> 'target' ->> 'url' \
         FROM announcements ORDER BY published_at NULLS LAST",
    )
    .fetch_all(pool)
    .await
    .map_err(text)?;

    migrator.undo(pool, BEFORE_V2).await.map_err(text)?;
    let reverted = sqlx::query_as(
        "SELECT left(title, 6), status, char_length(body)::bigint, link \
         FROM announcements ORDER BY published_at NULLS LAST",
    )
    .fetch_all(pool)
    .await
    .map_err(text)?;
    let seen_after_undo =
        sqlx::query_as("SELECT sub, announcements_seen_at IS NOT NULL FROM users ORDER BY sub")
            .fetch_all(pool)
            .await
            .map_err(text)?;

    Ok(Observed {
        unread_before,
        unread_after,
        migrated,
        reverted,
        seen_after_undo,
    })
}

#[tokio::test]
async fn spec_ann2_13_v1_rows_become_one_point_for_everyone_and_nobody_gains_or_loses_an_unread() {
    let Some(admin) = pool().await else {
        return;
    };

    let name = format!("announcements_v2_{}", Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE DATABASE {name}"))
        .execute(&admin)
        .await
        .expect("a scratch database can be created");

    let options: PgConnectOptions = (*admin.connect_options()).clone().database(&name);
    let scratch = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await
        .expect("the scratch database is reachable");

    let migrator = sqlx::migrate!("../autharie-core/migrations");
    let observed = walk(&migrator, &scratch).await;

    scratch.close().await;
    sqlx::query(&format!("DROP DATABASE {name} WITH (FORCE)"))
        .execute(&admin)
        .await
        .expect("the scratch database can be dropped");

    let unread = vec![
        ("joined-in-july".to_string(), 0),
        ("never-opened".to_string(), 2),
        ("opened-in-june".to_string(), 1),
    ];
    let one_point = |title: &str, title_length, text_length, url: Option<&str>| {
        (
            title.to_string(),
            "new".to_string(),
            false,
            "everyone".to_string(),
            1,
            title_length,
            text_length,
            url.map(str::to_string),
        )
    };
    assert_eq!(
        observed.expect("the migrations walked"),
        Observed {
            unread_before: unread.clone(),
            unread_after: unread,
            migrated: vec![
                one_point("tttttt", 60, 240, Some("https://autharie.fr/docs")),
                one_point("second", 6, 5, None),
                one_point("draft", 5, 1, None),
            ],
            reverted: vec![
                (
                    "tttttt".to_string(),
                    "published".to_string(),
                    301,
                    Some("https://autharie.fr/docs".to_string())
                ),
                ("second".to_string(), "published".to_string(), 12, None),
                ("draft".to_string(), "draft".to_string(), 7, None),
            ],
            seen_after_undo: vec![
                ("joined-in-july".to_string(), false),
                ("never-opened".to_string(), false),
                ("opened-in-june".to_string(), true),
            ],
        }
    );
}
