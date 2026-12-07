use chrono::{DateTime, Utc};
use sqlx::FromRow;
use uuid::Uuid;

use autharie_domain::{
    CoreError,
    announcements::{
        Announcement, AnnouncementBody, AnnouncementCursor, AnnouncementError, AnnouncementId,
        AnnouncementLink, AnnouncementPage, AnnouncementTitle, ports::AnnouncementRepository,
    },
    user::UserId,
};
use autharie_macros::repository;
use autharie_persistence::SharedTx;

#[derive(FromRow)]
struct AnnouncementRow {
    id: Uuid,
    title: String,
    body: String,
    link: Option<String>,
    status: String,
    published_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl AnnouncementRow {
    fn into_announcement(self) -> Result<Announcement, CoreError> {
        let id = self.id;
        let stored = |e: AnnouncementError| {
            CoreError::InternalError(format!("stored announcement {id} is invalid: {e}"))
        };

        Ok(Announcement {
            id: AnnouncementId(self.id),
            title: AnnouncementTitle::try_from(self.title).map_err(stored)?,
            body: AnnouncementBody::try_from(self.body).map_err(stored)?,
            link: self
                .link
                .map(AnnouncementLink::try_from)
                .transpose()
                .map_err(stored)?,
            status: self.status.parse()?,
            published_at: self.published_at,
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
impl AnnouncementRepository for PostgresAnnouncementRepository<'_> {
    async fn insert(&self, announcement: &Announcement) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            r#"
            INSERT INTO announcements
                (id, title, body, link, status, published_at, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            "#,
            announcement.id.0,
            announcement.title.as_str(),
            announcement.body.as_str(),
            announcement.link.as_ref().map(AnnouncementLink::as_str),
            announcement.status.as_str(),
            announcement.published_at,
            announcement.created_at,
            announcement.updated_at,
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("insert the announcement"))?;

        Ok(())
    }

    async fn find(&self, id: AnnouncementId) -> Result<Option<Announcement>, CoreError> {
        let mut tx = self.tx.lock().await;
        let row = sqlx::query_as!(
            AnnouncementRow,
            r#"
            SELECT id, title, body, link, status, published_at, created_at, updated_at
            FROM announcements
            WHERE id = $1
            "#,
            id.0
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(database_error("read the announcement"))?;

        row.map(AnnouncementRow::into_announcement).transpose()
    }

    async fn update_content(&self, announcement: &Announcement) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            r#"
            UPDATE announcements
            SET title = $2, body = $3, link = $4, updated_at = $5
            WHERE id = $1
            "#,
            announcement.id.0,
            announcement.title.as_str(),
            announcement.body.as_str(),
            announcement.link.as_ref().map(AnnouncementLink::as_str),
            announcement.updated_at,
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("update the announcement"))?;

        Ok(())
    }

    async fn publish(&self, id: AnnouncementId, at: DateTime<Utc>) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;
        let published = sqlx::query!(
            r#"
            UPDATE announcements
            SET status = 'published', published_at = $2, updated_at = $2
            WHERE id = $1 AND status = 'draft'
            "#,
            id.0,
            at
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("publish the announcement"))?;

        Ok(published.rows_affected() == 1)
    }

    async fn delete(&self, id: AnnouncementId) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;
        let deleted = sqlx::query!("DELETE FROM announcements WHERE id = $1", id.0)
            .execute(&mut ***tx)
            .await
            .map_err(database_error("delete the announcement"))?;

        Ok(deleted.rows_affected() == 1)
    }

    async fn list_published(
        &self,
        cursor: Option<&AnnouncementCursor>,
        limit: usize,
    ) -> Result<AnnouncementPage, CoreError> {
        let after = parse_cursor(cursor)?;
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                AnnouncementRow,
                r#"
                SELECT id, title, body, link, status, published_at, created_at, updated_at
                FROM announcements
                WHERE status = 'published'
                  AND ($1::timestamptz IS NULL OR (published_at, id) < ($1, $2::uuid))
                ORDER BY published_at DESC, id DESC
                LIMIT $3
                "#,
                after.map(|(at, _)| at),
                after.map(|(_, id)| id),
                limit as i64 + 1
            )
            .fetch_all(&mut ***tx)
            .await
            .map_err(database_error("list the published announcements"))?
        };

        page(rows, limit, |last| {
            last.published_at.unwrap_or(last.created_at)
        })
    }

    async fn list_all(
        &self,
        cursor: Option<&AnnouncementCursor>,
        limit: usize,
    ) -> Result<AnnouncementPage, CoreError> {
        let after = parse_cursor(cursor)?;
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                AnnouncementRow,
                r#"
                SELECT id, title, body, link, status, published_at, created_at, updated_at
                FROM announcements
                WHERE ($1::timestamptz IS NULL OR (created_at, id) < ($1, $2::uuid))
                ORDER BY created_at DESC, id DESC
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

        page(rows, limit, |last| last.created_at)
    }

    async fn unread_count(&self, user: UserId) -> Result<u64, CoreError> {
        let mut tx = self.tx.lock().await;
        let row = sqlx::query!(
            r#"
            SELECT count(a.id) AS "count!"
            FROM users u
            JOIN announcements a
              ON a.status = 'published'
             AND a.published_at > coalesce(u.announcements_seen_at, u.created_at)
            WHERE u.id = $1
            "#,
            user.0
        )
        .fetch_one(&mut ***tx)
        .await
        .map_err(database_error("count the unread announcements"))?;

        Ok(row.count as u64)
    }

    async fn mark_seen(&self, user: UserId, at: DateTime<Utc>) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;
        sqlx::query!(
            "UPDATE users SET announcements_seen_at = $2 WHERE id = $1",
            user.0,
            at
        )
        .execute(&mut ***tx)
        .await
        .map_err(database_error("record the announcements as seen"))?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
