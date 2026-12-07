use autharie_core::announcements::{
    Announcement, AnnouncementPage, AnnouncementStatus, commands::ListAnnouncementsCommand,
};
use axum::{Router, middleware::from_fn_with_state};
use axum_extra::routing::RouterExt;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, OpenApi, ToSchema};
use uuid::Uuid;

use crate::{
    handlers::announcements::{
        list_announcements::{__path_list_announcements_handler, list_announcements_handler},
        mark_seen::{__path_mark_announcements_seen_handler, mark_announcements_seen_handler},
        unread::{__path_count_unread_announcements_handler, count_unread_announcements_handler},
    },
    router::service_auth_middleware,
    state::AppState,
};

pub mod list_announcements;
pub mod mark_seen;
pub mod unread;

#[derive(OpenApi)]
#[openapi(
    paths(
        list_announcements_handler,
        count_unread_announcements_handler,
        mark_announcements_seen_handler,
    ),
    tags(
        (name = "announcements", description = "What was added to Autharie, for every signed-in user.")
    )
)]
pub struct AnnouncementApiDoc;

pub fn announcement_routes(app_state: AppState) -> Router<AppState> {
    Router::new()
        .typed_get(list_announcements_handler)
        .typed_get(count_unread_announcements_handler)
        .typed_put(mark_announcements_seen_handler)
        .layer(from_fn_with_state(
            app_state.clone(),
            service_auth_middleware,
        ))
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct AnnouncementView {
    pub id: Uuid,
    pub title: String,
    pub body: String,
    pub link: Option<String>,
    pub status: AnnouncementStatus,
    pub published_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<Announcement> for AnnouncementView {
    fn from(announcement: Announcement) -> Self {
        Self {
            id: announcement.id.0,
            title: announcement.title.as_str().to_string(),
            body: announcement.body.as_str().to_string(),
            link: announcement.link.map(|link| link.as_str().to_string()),
            status: announcement.status,
            published_at: announcement.published_at,
            created_at: announcement.created_at,
            updated_at: announcement.updated_at,
        }
    }
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct AnnouncementResponse {
    pub data: AnnouncementView,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct ListAnnouncementsResponse {
    pub data: Vec<AnnouncementView>,
    pub next_cursor: Option<String>,
}

impl From<AnnouncementPage> for ListAnnouncementsResponse {
    fn from(page: AnnouncementPage) -> Self {
        Self {
            data: page
                .announcements
                .into_iter()
                .map(AnnouncementView::from)
                .collect(),
            next_cursor: page.next_cursor.map(|cursor| cursor.0),
        }
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListAnnouncementsQuery {
    pub cursor: Option<String>,

    #[param(minimum = 1, maximum = 50, default = 20)]
    pub limit: Option<usize>,
}

impl From<ListAnnouncementsQuery> for ListAnnouncementsCommand {
    fn from(query: ListAnnouncementsQuery) -> Self {
        let command = Self::new(query.limit);

        match query.cursor {
            Some(cursor) => command.with_cursor(
                autharie_core::announcements::AnnouncementCursor::new(cursor),
            ),
            None => command,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::announcement_routes;
    use crate::test_helpers::app_state;

    #[tokio::test]
    async fn announcement_routes_builds() {
        let _router = announcement_routes(app_state());
    }
}
