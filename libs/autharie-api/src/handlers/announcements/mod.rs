use autharie_core::announcements::{
    self as domain, Announcement, AnnouncementCategory, AnnouncementCursor, AnnouncementIcon,
    AnnouncementPage, AnnouncementState, ReportedAnnouncement, UnreadAnnouncements,
    commands::{
        ActionInput, ActionTargetInput, AudienceInput, ListAnnouncementsCommand, PointInput,
    },
};
use autharie_core::organisation::OrganisationId;
use axum::{Router, middleware::from_fn_with_state};
use axum_extra::routing::RouterExt;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, OpenApi, ToSchema};
use uuid::Uuid;

use crate::{
    handlers::announcements::{
        click::{__path_record_announcement_click_handler, record_announcement_click_handler},
        image::{__path_announcement_image_handler, announcement_image_handler},
        list_announcements::{__path_list_announcements_handler, list_announcements_handler},
        mark_seen::{
            __path_mark_announcement_seen_handler, __path_mark_announcements_seen_handler,
            mark_announcement_seen_handler, mark_announcements_seen_handler,
        },
        unread::{__path_unread_announcements_handler, unread_announcements_handler},
    },
    router::service_auth_middleware,
    state::AppState,
};

pub mod click;
pub mod image;
pub mod list_announcements;
pub mod mark_seen;
pub mod unread;

#[derive(OpenApi)]
#[openapi(
    paths(
        list_announcements_handler,
        unread_announcements_handler,
        mark_announcements_seen_handler,
        mark_announcement_seen_handler,
        record_announcement_click_handler,
    ),
    tags(
        (name = "announcements", description = "What was added to Autharie, for the signed-in users it is meant for.")
    )
)]
pub struct AnnouncementApiDoc;

#[derive(OpenApi)]
#[openapi(paths(announcement_image_handler))]
pub struct AnnouncementImageApiDoc;

pub fn announcement_routes(app_state: AppState) -> Router<AppState> {
    Router::new()
        .typed_get(list_announcements_handler)
        .typed_get(unread_announcements_handler)
        .typed_put(mark_announcements_seen_handler)
        .typed_put(mark_announcement_seen_handler)
        .typed_put(record_announcement_click_handler)
        .layer(from_fn_with_state(
            app_state.clone(),
            service_auth_middleware,
        ))
        .typed_get(announcement_image_handler)
}

/// An image as it travels: its bytes, and nothing around them.
#[derive(ToSchema)]
#[schema(value_type = String, format = Binary)]
pub struct AnnouncementImageFile(pub Vec<u8>);

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AnnouncementPoint {
    #[schema(value_type = AnnouncementIcon)]
    pub icon: String,
    pub title: String,
    pub text: String,
}

impl From<&domain::Point> for AnnouncementPoint {
    fn from(point: &domain::Point) -> Self {
        Self {
            icon: point.icon.as_str().to_string(),
            title: point.title.as_str().to_string(),
            text: point.text.as_str().to_string(),
        }
    }
}

impl From<AnnouncementPoint> for PointInput {
    fn from(point: AnnouncementPoint) -> Self {
        Self {
            icon: point.icon,
            title: point.title,
            text: point.text,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AnnouncementActionTarget {
    Url { url: String },
    Page { page: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AnnouncementAction {
    pub label: String,
    pub target: AnnouncementActionTarget,
}

impl From<&domain::Action> for AnnouncementAction {
    fn from(action: &domain::Action) -> Self {
        Self {
            label: action.label.as_str().to_string(),
            target: match &action.target {
                domain::ActionTarget::Url(url) => AnnouncementActionTarget::Url {
                    url: url.as_str().to_string(),
                },
                domain::ActionTarget::Page(page) => AnnouncementActionTarget::Page {
                    page: page.as_str().to_string(),
                },
            },
        }
    }
}

impl From<AnnouncementAction> for ActionInput {
    fn from(action: AnnouncementAction) -> Self {
        Self {
            label: action.label,
            target: match action.target {
                AnnouncementActionTarget::Url { url } => ActionTargetInput::Url(url),
                AnnouncementActionTarget::Page { page } => ActionTargetInput::Page(page),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AnnouncementAudience {
    Everyone {},
    Organisations { organisation_ids: Vec<Uuid> },
}

impl From<&domain::Audience> for AnnouncementAudience {
    fn from(audience: &domain::Audience) -> Self {
        match audience {
            domain::Audience::Everyone => Self::Everyone {},
            domain::Audience::Organisations(ids) => Self::Organisations {
                organisation_ids: ids.iter().map(|id| id.0).collect(),
            },
        }
    }
}

impl From<AnnouncementAudience> for AudienceInput {
    fn from(audience: AnnouncementAudience) -> Self {
        match audience {
            AnnouncementAudience::Everyone {} => Self::Everyone,
            AnnouncementAudience::Organisations { organisation_ids } => {
                Self::Organisations(organisation_ids.into_iter().map(OrganisationId).collect())
            }
        }
    }
}

fn body_of(announcement: &Announcement) -> String {
    announcement
        .points
        .as_slice()
        .iter()
        .map(|point| format!("{}\n{}", point.title.as_str(), point.text.as_str()))
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn link_of(announcement: &Announcement) -> Option<String> {
    match announcement.action.as_ref().map(|action| &action.target) {
        Some(domain::ActionTarget::Url(url)) => Some(url.as_str().to_string()),
        _ => None,
    }
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct AnnouncementView {
    pub id: Uuid,
    pub title: String,
    pub category: AnnouncementCategory,
    pub important: bool,
    /// Where the header image is read, relative to the root of this API.
    pub image_path: Option<String>,
    pub points: Vec<AnnouncementPoint>,
    pub action: Option<AnnouncementAction>,
    pub published_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[schema(deprecated)]
    pub body: String,
    #[schema(deprecated)]
    pub link: Option<String>,
}

impl From<Announcement> for AnnouncementView {
    fn from(announcement: Announcement) -> Self {
        Self {
            body: body_of(&announcement),
            link: link_of(&announcement),
            id: announcement.id.0,
            title: announcement.title.as_str().to_string(),
            category: announcement.category,
            important: announcement.important,
            image_path: announcement.image.as_ref().map(domain::ImageKey::path),
            points: announcement
                .points
                .as_slice()
                .iter()
                .map(AnnouncementPoint::from)
                .collect(),
            action: announcement.action.as_ref().map(AnnouncementAction::from),
            published_at: announcement.published_at,
            created_at: announcement.created_at,
            updated_at: announcement.updated_at,
        }
    }
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct AnnouncementStatsView {
    pub views: u64,
    pub clicks: u64,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct PlatformAnnouncementView {
    pub id: Uuid,
    pub title: String,
    pub category: AnnouncementCategory,
    pub important: bool,
    /// Where the header image is read, relative to the root of this API.
    pub image_path: Option<String>,
    pub points: Vec<AnnouncementPoint>,
    pub action: Option<AnnouncementAction>,
    pub state: AnnouncementState,
    pub audience: AnnouncementAudience,
    pub published_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub stats: AnnouncementStatsView,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl PlatformAnnouncementView {
    pub fn at(reported: ReportedAnnouncement, now: DateTime<Utc>) -> Self {
        let ReportedAnnouncement {
            announcement,
            stats,
        } = reported;

        Self {
            id: announcement.id.0,
            title: announcement.title.as_str().to_string(),
            category: announcement.category,
            important: announcement.important,
            image_path: announcement.image.as_ref().map(domain::ImageKey::path),
            points: announcement
                .points
                .as_slice()
                .iter()
                .map(AnnouncementPoint::from)
                .collect(),
            action: announcement.action.as_ref().map(AnnouncementAction::from),
            state: announcement.state(now),
            audience: AnnouncementAudience::from(&announcement.audience),
            published_at: announcement.published_at,
            expires_at: announcement.expires_at,
            stats: AnnouncementStatsView {
                views: stats.views,
                clicks: stats.clicks,
            },
            created_at: announcement.created_at,
            updated_at: announcement.updated_at,
        }
    }
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct PlatformAnnouncementResponse {
    pub data: PlatformAnnouncementView,
}

impl PlatformAnnouncementResponse {
    pub fn at(reported: ReportedAnnouncement, now: DateTime<Utc>) -> Self {
        Self {
            data: PlatformAnnouncementView::at(reported, now),
        }
    }
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct ListPlatformAnnouncementsResponse {
    pub data: Vec<PlatformAnnouncementView>,
    pub next_cursor: Option<String>,
}

impl ListPlatformAnnouncementsResponse {
    pub fn at(page: AnnouncementPage<ReportedAnnouncement>, now: DateTime<Utc>) -> Self {
        Self {
            data: page
                .announcements
                .into_iter()
                .map(|reported| PlatformAnnouncementView::at(reported, now))
                .collect(),
            next_cursor: page.next_cursor.map(|cursor| cursor.0),
        }
    }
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

#[derive(Serialize, ToSchema, PartialEq)]
pub struct UnreadAnnouncementsView {
    pub count: u64,
    pub important: Option<AnnouncementView>,
}

#[derive(Serialize, ToSchema, PartialEq)]
pub struct UnreadAnnouncementsResponse {
    pub data: UnreadAnnouncementsView,
}

impl From<UnreadAnnouncements> for UnreadAnnouncementsResponse {
    fn from(unread: UnreadAnnouncements) -> Self {
        Self {
            data: UnreadAnnouncementsView {
                count: unread.count,
                important: unread.important.map(AnnouncementView::from),
            },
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
            Some(cursor) => command.with_cursor(AnnouncementCursor::new(cursor)),
            None => command,
        }
    }
}

#[cfg(test)]
mod tests {
    use autharie_core::announcements::{
        ActionLabel, AnnouncementId, AnnouncementLink, AnnouncementStats, AnnouncementTitle,
        ConsolePage, Points,
    };
    use chrono::Duration;
    use serde_json::json;
    use std::str::FromStr;

    use super::*;
    use crate::test_helpers::app_state;

    fn at() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-07T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn announcement() -> Announcement {
        Announcement::draft(
            AnnouncementId(Uuid::from_u128(1)),
            AnnouncementTitle::from_str("Title").unwrap(),
            AnnouncementCategory::Improvement,
            Points::try_from(vec![
                domain::Point::parse("rocket", "Faster", "Starts sooner.").unwrap(),
                domain::Point::parse("shield", "Safer", "Two lines\nof text.").unwrap(),
            ])
            .unwrap(),
            at(),
        )
    }

    fn action(target: domain::ActionTarget) -> domain::Action {
        domain::Action {
            label: ActionLabel::from_str("Open").unwrap(),
            target,
        }
    }

    #[tokio::test]
    async fn announcement_routes_builds() {
        let _router = announcement_routes(app_state());
    }

    #[tokio::test]
    async fn an_image_is_asked_for_without_a_token_and_nothing_else_is() {
        use axum::{
            body::Body,
            http::{Request, StatusCode},
        };
        use tower::ServiceExt;

        let state = app_state();
        let app = announcement_routes(state.clone()).with_state(state);
        let status_of = |uri: &'static str| {
            let app = app.clone();
            async move {
                app.oneshot(Request::get(uri).body(Body::empty()).unwrap())
                    .await
                    .unwrap()
                    .status()
            }
        };

        assert_eq!(
            status_of("/announcement-images/0123456789abcdef0123456789abcdef").await,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            status_of("/announcement-images/nope").await,
            StatusCode::NOT_FOUND
        );
        for guarded in ["/announcements", "/announcements/unread"] {
            assert_eq!(
                status_of(guarded).await,
                StatusCode::UNAUTHORIZED,
                "{guarded}"
            );
        }
    }

    #[test]
    fn a_reader_receives_the_content_and_nothing_about_the_audience() {
        let written = serde_json::to_value(AnnouncementView::from(Announcement {
            important: true,
            action: Some(action(domain::ActionTarget::Page(
                ConsolePage::from_str("deployment.backups").unwrap(),
            ))),
            audience: domain::Audience::Organisations(vec![OrganisationId(Uuid::from_u128(7))]),
            published_at: Some(at()),
            expires_at: Some(at() + Duration::days(1)),
            ..announcement()
        }))
        .unwrap();

        assert_eq!(written["category"], "improvement");
        assert_eq!(written["important"], true);
        assert_eq!(
            written["points"],
            json!([
                { "icon": "rocket", "title": "Faster", "text": "Starts sooner." },
                { "icon": "shield", "title": "Safer", "text": "Two lines\nof text." },
            ])
        );
        assert_eq!(
            written["action"],
            json!({ "label": "Open", "target": { "kind": "page", "page": "deployment.backups" } })
        );
        for hidden in ["audience", "expires_at", "state", "stats"] {
            assert!(written.get(hidden).is_none(), "{hidden}");
        }
        assert_eq!(written["image_path"], serde_json::Value::Null);
    }

    #[test]
    fn an_image_is_named_by_the_path_it_is_read_at() {
        let key = domain::ImageKey::from_str("0123456789abcdef0123456789abcdef").unwrap();
        let with_image = Announcement {
            image: Some(key),
            ..announcement()
        };
        let path = json!("/announcement-images/0123456789abcdef0123456789abcdef");

        let read = serde_json::to_value(AnnouncementView::from(with_image.clone())).unwrap();
        let staff = serde_json::to_value(PlatformAnnouncementView::at(
            ReportedAnnouncement {
                announcement: with_image,
                stats: AnnouncementStats::default(),
            },
            at(),
        ))
        .unwrap();

        assert_eq!(read["image_path"], path);
        assert_eq!(staff["image_path"], path);
    }

    #[test]
    fn the_v1_panel_still_finds_a_body_and_a_link() {
        let with_url = AnnouncementView::from(Announcement {
            action: Some(action(domain::ActionTarget::Url(
                AnnouncementLink::from_str("https://autharie.fr/docs").unwrap(),
            ))),
            ..announcement()
        });
        let with_page = AnnouncementView::from(Announcement {
            action: Some(action(domain::ActionTarget::Page(
                ConsolePage::from_str("deployment.backups").unwrap(),
            ))),
            ..announcement()
        });

        assert_eq!(
            with_url.body,
            "Faster\nStarts sooner.\n\nSafer\nTwo lines\nof text."
        );
        assert_eq!(with_url.link.as_deref(), Some("https://autharie.fr/docs"));
        assert_eq!(with_page.link, None);
        assert_eq!(AnnouncementView::from(announcement()).link, None);
    }

    #[test]
    fn staff_receives_the_state_at_the_instant_asked_the_audience_and_the_stats() {
        let reported = ReportedAnnouncement {
            announcement: Announcement {
                audience: domain::Audience::Organisations(vec![OrganisationId(Uuid::from_u128(7))]),
                published_at: Some(at()),
                expires_at: Some(at() + Duration::hours(1)),
                ..announcement()
            },
            stats: AnnouncementStats {
                views: 12,
                clicks: 3,
            },
        };
        let state_at = |now| {
            serde_json::to_value(PlatformAnnouncementView::at(reported.clone(), now)).unwrap()
                ["state"]
                .clone()
        };

        let written =
            serde_json::to_value(PlatformAnnouncementResponse::at(reported.clone(), at())).unwrap();

        assert_eq!(state_at(at() - Duration::seconds(1)), "scheduled");
        assert_eq!(state_at(at()), "live");
        assert_eq!(state_at(at() + Duration::hours(1)), "expired");
        assert_eq!(
            written["data"]["audience"],
            json!({
                "kind": "organisations",
                "organisation_ids": ["00000000-0000-0000-0000-000000000007"],
            })
        );
        assert_eq!(
            written["data"]["stats"],
            json!({ "views": 12, "clicks": 3 })
        );
        assert!(written["data"].get("body").is_none());
    }

    #[test]
    fn an_audience_for_everyone_is_written_by_its_kind_alone() {
        assert_eq!(
            serde_json::to_value(AnnouncementAudience::from(&domain::Audience::Everyone)).unwrap(),
            json!({ "kind": "everyone" })
        );
    }
}
