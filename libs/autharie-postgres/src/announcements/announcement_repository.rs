use std::collections::HashMap;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::FromRow;
use uuid::Uuid;

use autharie_domain::{
    CoreError,
    announcements::{
        Action, ActionLabel, ActionTarget, Announcement, AnnouncementCursor, AnnouncementError,
        AnnouncementId, AnnouncementLink, AnnouncementPage, AnnouncementStats, AnnouncementTitle,
        Audience, ConsolePage, ImageKey, Point, Points, ReportedAnnouncement, UnreadAnnouncements,
        ports::AnnouncementRepository,
    },
    organisation::OrganisationId,
    user::UserId,
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

#[derive(Deserialize)]
struct StoredPoint {
    icon: String,
    title: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum StoredTarget {
    Url { url: String },
    Page { page: String },
}

#[derive(Deserialize)]
struct StoredAction {
    label: String,
    target: StoredTarget,
}

impl TryFrom<StoredAction> for Action {
    type Error = AnnouncementError;

    fn try_from(stored: StoredAction) -> Result<Self, Self::Error> {
        Ok(Self {
            label: ActionLabel::from_str(stored.label.as_str())?,
            target: match stored.target {
                StoredTarget::Url { url } => {
                    ActionTarget::Url(AnnouncementLink::from_str(url.as_str())?)
                }
                StoredTarget::Page { page } => {
                    ActionTarget::Page(ConsolePage::from_str(page.as_str())?)
                }
            },
        })
    }
}

fn points_json(points: &Points) -> Value {
    points
        .as_slice()
        .iter()
        .map(|point| {
            json!({
                "icon": point.icon.as_str(),
                "title": point.title.as_str(),
                "text": point.text.as_str(),
            })
        })
        .collect()
}

fn action_json(action: &Action) -> Value {
    let target = match &action.target {
        ActionTarget::Url(url) => json!({ "kind": "url", "url": url.as_str() }),
        ActionTarget::Page(page) => json!({ "kind": "page", "page": page.as_str() }),
    };

    json!({ "label": action.label.as_str(), "target": target })
}

fn organisation_uuids(audience: &Audience) -> Vec<Uuid> {
    audience
        .organisation_ids()
        .iter()
        .map(|organisation| organisation.0)
        .collect()
}

#[derive(FromRow)]
struct AnnouncementRow {
    id: Uuid,
    title: String,
    category: String,
    important: bool,
    image_key: Option<String>,
    points: Value,
    action: Option<Value>,
    audience: String,
    organisation_ids: Vec<Uuid>,
    published_at: Option<DateTime<Utc>>,
    expires_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl AnnouncementRow {
    fn into_announcement(self) -> Result<Announcement, CoreError> {
        let id = self.id;
        let invalid = |e: AnnouncementError| {
            CoreError::InternalError(format!("stored announcement {id} is invalid: {e}"))
        };
        let unreadable = |e: serde_json::Error| {
            CoreError::InternalError(format!("stored announcement {id} is unreadable: {e}"))
        };

        let points = serde_json::from_value::<Vec<StoredPoint>>(self.points)
            .map_err(unreadable)?
            .iter()
            .map(|point| Point::parse(&point.icon, &point.title, &point.text))
            .collect::<Result<Vec<_>, _>>()
            .and_then(Points::try_from)
            .map_err(invalid)?;
        let action = self
            .action
            .map(serde_json::from_value::<StoredAction>)
            .transpose()
            .map_err(unreadable)?
            .map(Action::try_from)
            .transpose()
            .map_err(invalid)?;
        let image = self
            .image_key
            .as_deref()
            .map(ImageKey::from_str)
            .transpose()
            .map_err(invalid)?;
        let audience = match self.audience.as_str() {
            "everyone" => Audience::Everyone,
            "organisations" => Audience::Organisations(
                self.organisation_ids
                    .into_iter()
                    .map(OrganisationId)
                    .collect(),
            ),
            other => {
                return Err(CoreError::InternalError(format!(
                    "stored announcement {id} has the unknown audience '{other}'"
                )));
            }
        };

        Ok(Announcement {
            id: AnnouncementId(self.id),
            title: AnnouncementTitle::from_str(self.title.as_str()).map_err(invalid)?,
            category: self.category.parse().map_err(invalid)?,
            important: self.important,
            image,
            points,
            action,
            audience,
            published_at: self.published_at,
            expires_at: self.expires_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = Announcement, backend = Postgres)]
pub struct PostgresAnnouncementRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresAnnouncementRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }

    async fn replace_organisations(&self, announcement: &Announcement) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            "DELETE FROM announcement_organisations WHERE announcement_id = $1",
            announcement.id.0
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("clear the audience of the announcement"))?;

        sqlx::query!(
            r#"
            INSERT INTO announcement_organisations (announcement_id, organisation_id)
            SELECT $1, organisation_id
            FROM unnest($2::uuid[]) AS named(organisation_id)
            "#,
            announcement.id.0,
            &organisation_uuids(&announcement.audience)
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("write the audience of the announcement"))?;

        Ok(())
    }

    async fn stats_of(&self, ids: &[Uuid]) -> Result<HashMap<Uuid, AnnouncementStats>, CoreError> {
        let mut tx = self.tx.lock().await;
        let rows = sqlx::query!(
            r#"
            SELECT announcement_id,
                   count(*) AS "views!",
                   count(clicked_at) AS "clicks!"
            FROM announcement_reads
            WHERE announcement_id = ANY($1)
            GROUP BY announcement_id
            "#,
            ids
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(database_error("count the reads of the announcements"))?;

        Ok(rows
            .into_iter()
            .map(|row| {
                (
                    row.announcement_id,
                    AnnouncementStats {
                        views: row.views as u64,
                        clicks: row.clicks as u64,
                    },
                )
            })
            .collect())
    }
}

fn database_error(action: &'static str) -> impl Fn(sqlx::Error) -> CoreError {
    move |e| CoreError::DatabaseError {
        message: format!("Failed to {action}: {e}"),
    }
}

fn parse_cursor(
    cursor: Option<&AnnouncementCursor>,
) -> Result<Option<(DateTime<Utc>, Uuid)>, CoreError> {
    let Some(cursor) = cursor else {
        return Ok(None);
    };
    let invalid = || AnnouncementError::Invalid {
        field: "cursor",
        reason: "is not a cursor this API issued".to_string(),
    };

    let (timestamp, id) = cursor.0.split_once('|').ok_or_else(invalid)?;
    let at = DateTime::parse_from_rfc3339(timestamp)
        .map_err(|_| invalid())?
        .with_timezone(&Utc);
    let id = Uuid::parse_str(id).map_err(|_| invalid())?;

    Ok(Some((at, id)))
}

fn page(
    mut rows: Vec<AnnouncementRow>,
    limit: usize,
    sorted_on: impl Fn(&Announcement) -> DateTime<Utc>,
) -> Result<AnnouncementPage, CoreError> {
    let more = rows.len() > limit;
    rows.truncate(limit);

    let announcements = rows
        .into_iter()
        .map(AnnouncementRow::into_announcement)
        .collect::<Result<Vec<_>, _>>()?;

    let next_cursor = match announcements.last() {
        Some(last) if more => Some(AnnouncementCursor::new(format!(
            "{}|{}",
            sorted_on(last).to_rfc3339(),
            last.id.0
        ))),
        _ => None,
    };

    Ok(AnnouncementPage {
        announcements,
        next_cursor,
    })
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl AnnouncementRepository for PostgresAnnouncementRepository<'_> {
    async fn insert(&self, announcement: &Announcement) -> Result<(), CoreError> {
        {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                INSERT INTO announcements
                    (id, title, category, important, image_key, points, action, audience,
                     published_at, expires_at, created_at, updated_at)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
                "#,
                announcement.id.0,
                announcement.title.as_str(),
                announcement.category.as_str(),
                announcement.important,
                announcement.image.as_ref().map(ImageKey::as_str),
                points_json(&announcement.points),
                announcement.action.as_ref().map(action_json),
                announcement.audience.kind(),
                announcement.published_at,
                announcement.expires_at,
                announcement.created_at,
                announcement.updated_at,
            )
            .execute(&mut ***tx)
            .await
            .map_err(database_error("insert the announcement"))?;
        }

        self.replace_organisations(announcement).await
    }

    async fn find_for_update(&self, id: AnnouncementId) -> Result<Option<Announcement>, CoreError> {
        let mut tx = self.tx.lock().await;
        let row = sqlx::query_as!(
            AnnouncementRow,
            r#"
            SELECT a.id, a.title, a.category, a.important, a.image_key, a.points, a.action,
                   a.audience,
                   ARRAY(
                       SELECT o.organisation_id
                       FROM announcement_organisations o
                       WHERE o.announcement_id = a.id
                       ORDER BY o.organisation_id
                   ) AS "organisation_ids!",
                   a.published_at, a.expires_at, a.created_at, a.updated_at
            FROM announcements a
            WHERE a.id = $1
            FOR UPDATE OF a
            "#,
            id.0
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(database_error("read the announcement"))?;

        row.map(AnnouncementRow::into_announcement).transpose()
    }

    async fn update(&self, announcement: &Announcement) -> Result<(), CoreError> {
        {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                UPDATE announcements
                SET title = $2, category = $3, important = $4, image_key = $5, points = $6,
                    action = $7, audience = $8, published_at = $9, expires_at = $10,
                    updated_at = $11
                WHERE id = $1
                "#,
                announcement.id.0,
                announcement.title.as_str(),
                announcement.category.as_str(),
                announcement.important,
                announcement.image.as_ref().map(ImageKey::as_str),
                points_json(&announcement.points),
                announcement.action.as_ref().map(action_json),
                announcement.audience.kind(),
                announcement.published_at,
                announcement.expires_at,
                announcement.updated_at,
            )
            .execute(&mut ***tx)
            .await
            .map_err(database_error("update the announcement"))?;
        }

        self.replace_organisations(announcement).await
    }

    async fn delete(&self, id: AnnouncementId) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;
        let deleted = sqlx::query!("DELETE FROM announcements WHERE id = $1", id.0)
            .execute(&mut ***tx)
            .await
            .map_err(database_error("delete the announcement"))?;

        Ok(deleted.rows_affected() == 1)
    }

    async fn unknown_organisations(
        &self,
        ids: &[OrganisationId],
    ) -> Result<Vec<OrganisationId>, CoreError> {
        let ids: Vec<Uuid> = ids.iter().map(|id| id.0).collect();
        let mut tx = self.tx.lock().await;
        let unknown = sqlx::query_scalar!(
            r#"
            SELECT named.id AS "id!"
            FROM unnest($1::uuid[]) AS named(id)
            WHERE NOT EXISTS (
                SELECT 1
                FROM organisations o
                WHERE o.id = named.id AND o.deleted_at IS NULL
            )
            "#,
            &ids
        )
        .fetch_all(&mut ***tx)
        .await
        .map_err(database_error("look the audience up"))?;

        Ok(unknown.into_iter().map(OrganisationId).collect())
    }

    async fn list_reaching(
        &self,
        user: UserId,
        now: DateTime<Utc>,
        cursor: Option<&AnnouncementCursor>,
        limit: usize,
    ) -> Result<AnnouncementPage, CoreError> {
        let after = parse_cursor(cursor)?;
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                AnnouncementRow,
                r#"
                SELECT a.id, a.title, a.category, a.important, a.image_key, a.points, a.action,
                       a.audience,
                       ARRAY(
                           SELECT o.organisation_id
                           FROM announcement_organisations o
                           WHERE o.announcement_id = a.id
                           ORDER BY o.organisation_id
                       ) AS "organisation_ids!",
                       a.published_at, a.expires_at, a.created_at, a.updated_at
                FROM announcements a
                WHERE announcement_reaches(a, $1, $2)
                  AND ($3::timestamptz IS NULL OR (a.published_at, a.id) < ($3, $4::uuid))
                ORDER BY a.published_at DESC, a.id DESC
                LIMIT $5
                "#,
                user.0,
                now,
                after.map(|(at, _)| at),
                after.map(|(_, id)| id),
                limit as i64 + 1
            )
            .fetch_all(&mut ***tx)
            .await
            .map_err(database_error("list the announcements reaching the user"))?
        };

        page(rows, limit, |last| {
            last.published_at.unwrap_or(last.created_at)
        })
    }

    async fn list_all(
        &self,
        cursor: Option<&AnnouncementCursor>,
        limit: usize,
    ) -> Result<AnnouncementPage<ReportedAnnouncement>, CoreError> {
        let after = parse_cursor(cursor)?;
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                AnnouncementRow,
                r#"
                SELECT a.id, a.title, a.category, a.important, a.image_key, a.points, a.action,
                       a.audience,
                       ARRAY(
                           SELECT o.organisation_id
                           FROM announcement_organisations o
                           WHERE o.announcement_id = a.id
                           ORDER BY o.organisation_id
                       ) AS "organisation_ids!",
                       a.published_at, a.expires_at, a.created_at, a.updated_at
                FROM announcements a
                WHERE ($1::timestamptz IS NULL OR (a.created_at, a.id) < ($1, $2::uuid))
                ORDER BY a.created_at DESC, a.id DESC
                LIMIT $3
                "#,
                after.map(|(at, _)| at),
                after.map(|(_, id)| id),
                limit as i64 + 1
            )
            .fetch_all(&mut ***tx)
            .await
            .map_err(database_error("list the announcements"))?
        };

        let listed = page(rows, limit, |last| last.created_at)?;
        let ids: Vec<Uuid> = listed.announcements.iter().map(|item| item.id.0).collect();
        let mut stats = self.stats_of(&ids).await?;

        Ok(AnnouncementPage {
            announcements: listed
                .announcements
                .into_iter()
                .map(|announcement| ReportedAnnouncement {
                    stats: stats.remove(&announcement.id.0).unwrap_or_default(),
                    announcement,
                })
                .collect(),
            next_cursor: listed.next_cursor,
        })
    }

    async fn stats(&self, id: AnnouncementId) -> Result<AnnouncementStats, CoreError> {
        Ok(self
            .stats_of(&[id.0])
            .await?
            .remove(&id.0)
            .unwrap_or_default())
    }

    async fn unread(
        &self,
        user: UserId,
        now: DateTime<Utc>,
    ) -> Result<UnreadAnnouncements, CoreError> {
        let mut tx = self.tx.lock().await;
        let count = sqlx::query_scalar!(
            r#"
            SELECT count(*) AS "count!"
            FROM announcements a
            JOIN users u ON u.id = $1
            WHERE announcement_reaches(a, u.id, $2)
              AND a.published_at > u.created_at
              AND NOT EXISTS (
                  SELECT 1
                  FROM announcement_reads r
                  WHERE r.announcement_id = a.id AND r.user_id = u.id
              )
            "#,
            user.0,
            now
        )
        .fetch_one(&mut ***tx)
        .await
        .map_err(database_error("count the unread announcements"))?;

        let important = sqlx::query_as!(
            AnnouncementRow,
            r#"
            SELECT a.id, a.title, a.category, a.important, a.image_key, a.points, a.action,
                   a.audience,
                   ARRAY(
                       SELECT o.organisation_id
                       FROM announcement_organisations o
                       WHERE o.announcement_id = a.id
                       ORDER BY o.organisation_id
                   ) AS "organisation_ids!",
                   a.published_at, a.expires_at, a.created_at, a.updated_at
            FROM announcements a
            JOIN users u ON u.id = $1
            WHERE a.important
              AND announcement_reaches(a, u.id, $2)
              AND a.published_at > u.created_at
              AND NOT EXISTS (
                  SELECT 1
                  FROM announcement_reads r
                  WHERE r.announcement_id = a.id AND r.user_id = u.id
              )
            ORDER BY a.published_at DESC, a.id DESC
            LIMIT 1
            "#,
            user.0,
            now
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(database_error("read the unread important announcement"))?;

        Ok(UnreadAnnouncements {
            count: count as u64,
            important: important
                .map(AnnouncementRow::into_announcement)
                .transpose()?,
        })
    }

    async fn record_reads(&self, user: UserId, now: DateTime<Utc>) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            r#"
            INSERT INTO announcement_reads (announcement_id, user_id, seen_at)
            SELECT a.id, $1, $2
            FROM announcements a
            WHERE announcement_reaches(a, $1, $2)
            ON CONFLICT DO NOTHING
            "#,
            user.0,
            now
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("record the announcements as read"))?;

        Ok(())
    }

    async fn record_read(
        &self,
        id: AnnouncementId,
        user: UserId,
        now: DateTime<Utc>,
    ) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;
        let reached = sqlx::query_scalar!(
            r#"
            WITH reached AS (
                SELECT a.id
                FROM announcements a
                WHERE a.id = $1 AND announcement_reaches(a, $2, $3)
            ),
            written AS (
                INSERT INTO announcement_reads (announcement_id, user_id, seen_at)
                SELECT id, $2, $3 FROM reached
                ON CONFLICT DO NOTHING
            )
            SELECT count(*) AS "reached!" FROM reached
            "#,
            id.0,
            user.0,
            now
        )
        .fetch_one(&mut ***tx)
        .await
        .map_err(database_error("record the announcement as read"))?;

        Ok(reached == 1)
    }

    async fn record_click(
        &self,
        id: AnnouncementId,
        user: UserId,
        now: DateTime<Utc>,
    ) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;
        let reached = sqlx::query_scalar!(
            r#"
            WITH reached AS (
                SELECT a.id
                FROM announcements a
                WHERE a.id = $1 AND announcement_reaches(a, $2, $3)
            ),
            written AS (
                INSERT INTO announcement_reads (announcement_id, user_id, seen_at, clicked_at)
                SELECT id, $2, $3, $3 FROM reached
                ON CONFLICT (announcement_id, user_id) DO UPDATE
                SET clicked_at = coalesce(announcement_reads.clicked_at, EXCLUDED.clicked_at)
            )
            SELECT count(*) AS "reached!" FROM reached
            "#,
            id.0,
            user.0,
            now
        )
        .fetch_one(&mut ***tx)
        .await
        .map_err(database_error("record the click on the announcement"))?;

        Ok(reached == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row() -> AnnouncementRow {
        let at = DateTime::parse_from_rfc3339("2026-12-07T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        AnnouncementRow {
            id: Uuid::from_u128(1),
            title: "title".to_string(),
            category: "fix".to_string(),
            important: true,
            image_key: None,
            points: json!([{ "icon": "bolt", "title": "p", "text": "t" }]),
            action: None,
            audience: "everyone".to_string(),
            organisation_ids: Vec::new(),
            published_at: None,
            expires_at: None,
            created_at: at,
            updated_at: at,
        }
    }

    #[test]
    fn no_cursor_means_the_first_page() {
        assert_eq!(parse_cursor(None).unwrap(), None);
    }

    #[test]
    fn a_cursor_round_trips() {
        let cursor = AnnouncementCursor::new(
            "2026-01-01T00:00:00+00:00|aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        );

        let (at, id) = parse_cursor(Some(&cursor)).unwrap().unwrap();

        assert_eq!(at.to_rfc3339(), "2026-01-01T00:00:00+00:00");
        assert_eq!(id.to_string(), "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa");
    }

    #[test]
    fn a_malformed_cursor_is_a_bound_violation_naming_the_field() {
        for value in [
            "bad",
            "not-a-time|aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
            "2026-01-01T00:00:00Z|not-a-uuid",
        ] {
            let refused = parse_cursor(Some(&AnnouncementCursor::new(value))).unwrap_err();

            assert!(matches!(
                refused,
                CoreError::Announcement(AnnouncementError::Invalid {
                    field: "cursor",
                    ..
                })
            ));
        }
    }

    #[test]
    fn what_is_written_for_points_and_action_reads_back_the_same() {
        let points = Points::try_from(vec![
            Point::parse("rocket", "first", "one").unwrap(),
            Point::parse("shield", "second", "two").unwrap(),
        ])
        .unwrap();
        let actions = [
            Action {
                label: ActionLabel::from_str("Read").unwrap(),
                target: ActionTarget::Url(AnnouncementLink::from_str("https://a.fr/x").unwrap()),
            },
            Action {
                label: ActionLabel::from_str("Open").unwrap(),
                target: ActionTarget::Page(ConsolePage::from_str("deployment.backups").unwrap()),
            },
        ];

        for action in actions {
            let read = AnnouncementRow {
                points: points_json(&points),
                action: Some(action_json(&action)),
                ..row()
            }
            .into_announcement()
            .unwrap();

            assert_eq!(read.points, points);
            assert_eq!(read.action, Some(action));
        }
    }

    #[test]
    fn an_audience_of_organisations_that_lost_them_all_stays_an_audience_of_organisations() {
        let read = AnnouncementRow {
            audience: "organisations".to_string(),
            ..row()
        }
        .into_announcement()
        .unwrap();

        assert_eq!(read.audience, Audience::Organisations(Vec::new()));
    }

    #[test]
    fn a_stored_row_the_domain_would_refuse_is_an_internal_error() {
        let broken = [
            AnnouncementRow {
                points: json!([]),
                ..row()
            },
            AnnouncementRow {
                points: json!([{ "icon": "unicorn", "title": "p", "text": "t" }]),
                ..row()
            },
            AnnouncementRow {
                points: json!("not a list"),
                ..row()
            },
            AnnouncementRow {
                category: "urgent".to_string(),
                ..row()
            },
            AnnouncementRow {
                audience: "plan".to_string(),
                ..row()
            },
            AnnouncementRow {
                action: Some(json!({ "label": "x", "target": { "kind": "mail" } })),
                ..row()
            },
        ];

        for row in broken {
            assert!(matches!(
                row.into_announcement(),
                Err(CoreError::InternalError(_))
            ));
        }
    }
}
