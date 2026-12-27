pub mod commands;
pub mod content;
pub mod image;
pub mod ports;
pub mod service;

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::Serialize;
use thiserror::Error;
use utoipa::ToSchema;
use uuid::Uuid;

pub use crate::images::{ImageFormat, MAX_IMAGE_BYTES};
pub use content::{
    Action, ActionLabel, ActionTarget, AnnouncementCategory, AnnouncementIcon, AnnouncementLink,
    Audience, ConsolePage, Point, PointText, PointTitle, Points,
};
pub use image::{ImageBytes, ImageKey};

pub const MAX_TITLE_LENGTH: usize = 120;
pub const DEFAULT_PAGE_SIZE: usize = 20;
pub const MAX_PAGE_SIZE: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AnnouncementError {
    #[error("{field}: {reason}")]
    Invalid { field: &'static str, reason: String },

    #[error("no announcement '{id}'")]
    NotFound { id: AnnouncementId },

    #[error("announcement '{id}' is already published")]
    AlreadyPublished { id: AnnouncementId },

    #[error("announcement '{id}' is a draft")]
    NotPublished { id: AnnouncementId },

    #[error("image: must weigh at most {max} bytes")]
    ImageTooLarge { max: usize },

    #[error("image: must be a PNG, a JPEG or a WebP")]
    UnsupportedImage,

    #[error("no such image")]
    ImageNotFound,

    #[error("this installation stores no announcement images")]
    ImagesUnavailable,
}

impl AnnouncementError {
    pub(crate) fn invalid(field: &'static str, reason: impl Into<String>) -> Self {
        Self::Invalid {
            field,
            reason: reason.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
#[serde(transparent)]
#[schema(value_type = String, format = Uuid)]
pub struct AnnouncementId(pub Uuid);

impl fmt::Display for AnnouncementId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

pub(crate) fn trimmed_within(
    field: &'static str,
    value: &str,
    max: usize,
) -> Result<String, AnnouncementError> {
    let value = value.trim();
    let length = value.chars().count();

    if length == 0 || length > max {
        return Err(AnnouncementError::invalid(
            field,
            format!("must hold between 1 and {max} characters"),
        ));
    }

    Ok(value.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnouncementTitle(String);

impl AnnouncementTitle {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for AnnouncementTitle {
    type Err = AnnouncementError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        trimmed_within("title", value, MAX_TITLE_LENGTH).map(Self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnnouncementState {
    Draft,
    Scheduled,
    Live,
    Expired,
}

impl AnnouncementState {
    pub fn at(
        published_at: Option<DateTime<Utc>>,
        expires_at: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Self {
        match published_at {
            None => Self::Draft,
            Some(published_at) if published_at > now => Self::Scheduled,
            Some(_) if expires_at.is_some_and(|expires_at| expires_at <= now) => Self::Expired,
            Some(_) => Self::Live,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Scheduled => "scheduled",
            Self::Live => "live",
            Self::Expired => "expired",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announcement {
    pub id: AnnouncementId,
    pub title: AnnouncementTitle,
    pub category: AnnouncementCategory,
    pub important: bool,
    pub image: Option<ImageKey>,
    pub points: Points,
    pub action: Option<Action>,
    pub audience: Audience,
    pub published_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Announcement {
    pub fn draft(
        id: AnnouncementId,
        title: AnnouncementTitle,
        category: AnnouncementCategory,
        points: Points,
        at: DateTime<Utc>,
    ) -> Self {
        Self {
            id,
            title,
            category,
            important: false,
            image: None,
            points,
            action: None,
            audience: Audience::Everyone,
            published_at: None,
            expires_at: None,
            created_at: at,
            updated_at: at,
        }
    }

    pub fn state(&self, now: DateTime<Utc>) -> AnnouncementState {
        AnnouncementState::at(self.published_at, self.expires_at, now)
    }

    pub fn publish(
        &mut self,
        at: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Result<(), AnnouncementError> {
        if matches!(
            self.state(now),
            AnnouncementState::Live | AnnouncementState::Expired
        ) {
            return Err(AnnouncementError::AlreadyPublished { id: self.id });
        }
        if at.is_some_and(|at| at <= now) {
            return Err(AnnouncementError::invalid("at", "must be in the future"));
        }

        let published_at = at.unwrap_or(now);
        if self
            .expires_at
            .is_some_and(|expires_at| expires_at <= published_at)
        {
            return Err(AnnouncementError::invalid(
                "expires_at",
                "must be later than the publication",
            ));
        }

        self.published_at = Some(published_at);
        self.updated_at = now;

        Ok(())
    }

    pub fn unpublish(&mut self, now: DateTime<Utc>) -> Result<(), AnnouncementError> {
        if self.published_at.is_none() {
            return Err(AnnouncementError::NotPublished { id: self.id });
        }

        self.published_at = None;
        self.updated_at = now;

        Ok(())
    }

    pub fn expire(
        &mut self,
        expires_at: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Result<(), AnnouncementError> {
        if let Some(expires_at) = expires_at {
            if expires_at <= now {
                return Err(AnnouncementError::invalid(
                    "expires_at",
                    "must be in the future",
                ));
            }
            if self
                .published_at
                .is_some_and(|published_at| expires_at <= published_at)
            {
                return Err(AnnouncementError::invalid(
                    "expires_at",
                    "must be later than the publication",
                ));
            }
        }

        self.expires_at = expires_at;

        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AnnouncementStats {
    pub views: u64,
    pub clicks: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportedAnnouncement {
    pub announcement: Announcement,
    pub stats: AnnouncementStats,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplacedImage {
    pub announcement: ReportedAnnouncement,
    pub discarded: Option<ImageKey>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadAnnouncements {
    pub count: u64,
    pub important: Option<Announcement>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnouncementCursor(pub String);

impl AnnouncementCursor {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnouncementPage<T = Announcement> {
    pub announcements: Vec<T>,
    pub next_cursor: Option<AnnouncementCursor>,
}

#[cfg(test)]
mod tests {
    use chrono::Duration;

    use super::*;

    fn invalid_field(error: AnnouncementError) -> &'static str {
        let AnnouncementError::Invalid { field, .. } = error else {
            panic!("not a bound violation: {error}");
        };
        field
    }

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-07T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn later(seconds: i64) -> DateTime<Utc> {
        now() + Duration::seconds(seconds)
    }

    fn draft() -> Announcement {
        Announcement::draft(
            AnnouncementId(Uuid::from_u128(1)),
            AnnouncementTitle::from_str("t").unwrap(),
            AnnouncementCategory::New,
            Points::try_from(vec![Point::parse("star", "p", "t").unwrap()]).unwrap(),
            now(),
        )
    }

    #[test]
    fn a_title_is_trimmed() {
        let title = AnnouncementTitle::from_str("  Hello  ").unwrap();

        assert_eq!(title.as_str(), "Hello");
    }

    #[test]
    fn an_empty_or_blank_title_is_refused() {
        assert!(AnnouncementTitle::from_str("").is_err());
        assert!(AnnouncementTitle::from_str("   \n\t ").is_err());
    }

    #[test]
    fn a_title_holds_120_characters_counted_after_trimming() {
        assert!(AnnouncementTitle::from_str("a".repeat(120).as_str()).is_ok());
        assert!(AnnouncementTitle::from_str(format!("  {}  ", "é".repeat(120)).as_str()).is_ok());
        assert!(AnnouncementTitle::from_str("🎉".repeat(121).as_str()).is_err());
    }

    #[test]
    fn a_refusal_names_the_field() {
        let refused = AnnouncementTitle::from_str("").unwrap_err();

        assert!(refused.to_string().starts_with("title:"));
        assert_eq!(invalid_field(refused), "title");
    }

    #[test]
    fn the_state_follows_the_two_dates_and_the_clock() {
        let at = AnnouncementState::at;

        assert_eq!(at(None, None, now()), AnnouncementState::Draft);
        assert_eq!(at(None, Some(later(-5)), now()), AnnouncementState::Draft);
        assert_eq!(
            at(Some(later(1)), None, now()),
            AnnouncementState::Scheduled
        );
        assert_eq!(at(Some(now()), None, now()), AnnouncementState::Live);
        assert_eq!(
            at(Some(later(-10)), Some(later(1)), now()),
            AnnouncementState::Live
        );
        assert_eq!(
            at(Some(later(-10)), Some(now()), now()),
            AnnouncementState::Expired
        );
        assert_eq!(
            at(Some(later(-10)), Some(later(-5)), now()),
            AnnouncementState::Expired
        );
    }

    #[test]
    fn the_state_on_the_wire_is_lowercase() {
        for state in [
            AnnouncementState::Draft,
            AnnouncementState::Scheduled,
            AnnouncementState::Live,
            AnnouncementState::Expired,
        ] {
            assert_eq!(
                serde_json::to_value(state).unwrap(),
                serde_json::Value::String(state.as_str().to_string())
            );
        }
    }

    #[test]
    fn a_new_announcement_is_a_draft_for_everyone() {
        let announcement = draft();

        assert_eq!(announcement.state(now()), AnnouncementState::Draft);
        assert_eq!(announcement.audience, Audience::Everyone);
        assert!(!announcement.important);
        assert!(announcement.action.is_none());
        assert!(announcement.expires_at.is_none());
    }

    #[test]
    fn publishing_without_a_date_goes_live_now() {
        let mut announcement = draft();

        announcement.publish(None, later(5)).unwrap();

        assert_eq!(announcement.published_at, Some(later(5)));
        assert_eq!(announcement.updated_at, later(5));
        assert_eq!(announcement.state(later(5)), AnnouncementState::Live);
    }

    #[test]
    fn publishing_with_a_future_date_schedules() {
        let mut announcement = draft();

        announcement.publish(Some(later(60)), now()).unwrap();

        assert_eq!(announcement.state(later(59)), AnnouncementState::Scheduled);
        assert_eq!(announcement.state(later(60)), AnnouncementState::Live);
    }

    #[test]
    fn a_schedule_in_the_past_or_at_this_instant_is_refused() {
        for at in [later(-1), now()] {
            let mut announcement = draft();

            let refused = announcement.publish(Some(at), now()).unwrap_err();

            assert_eq!(invalid_field(refused), "at");
            assert!(announcement.published_at.is_none());
        }
    }

    #[test]
    fn a_scheduled_announcement_can_be_rescheduled_or_published_now() {
        let mut announcement = draft();
        announcement.publish(Some(later(60)), now()).unwrap();

        announcement.publish(Some(later(120)), now()).unwrap();
        assert_eq!(announcement.published_at, Some(later(120)));

        announcement.publish(None, later(1)).unwrap();
        assert_eq!(announcement.published_at, Some(later(1)));
    }

    #[test]
    fn a_live_or_expired_announcement_cannot_be_published_again() {
        let mut live = draft();
        live.publish(None, now()).unwrap();
        let mut expired = draft();
        expired.expire(Some(later(10)), now()).unwrap();
        expired.publish(None, now()).unwrap();

        assert!(matches!(
            live.publish(None, later(5)),
            Err(AnnouncementError::AlreadyPublished { .. })
        ));
        assert!(matches!(
            expired.publish(None, later(20)),
            Err(AnnouncementError::AlreadyPublished { .. })
        ));
        assert_eq!(live.published_at, Some(now()));
    }

    #[test]
    fn publishing_past_the_end_date_is_refused() {
        let mut announcement = draft();
        announcement.expire(Some(later(10)), now()).unwrap();

        assert_eq!(
            invalid_field(announcement.publish(None, later(10)).unwrap_err()),
            "expires_at"
        );
        assert_eq!(
            invalid_field(announcement.publish(Some(later(30)), later(1)).unwrap_err()),
            "expires_at"
        );
        assert!(announcement.published_at.is_none());
    }

    #[test]
    fn unpublishing_returns_to_draft_and_a_draft_cannot_be_unpublished() {
        let mut announcement = draft();
        announcement.publish(Some(later(60)), now()).unwrap();

        announcement.unpublish(later(1)).unwrap();

        assert_eq!(announcement.state(later(120)), AnnouncementState::Draft);
        assert_eq!(announcement.updated_at, later(1));
        assert!(matches!(
            announcement.unpublish(later(2)),
            Err(AnnouncementError::NotPublished { .. })
        ));
    }

    #[test]
    fn an_end_date_is_in_the_future_and_after_the_publication() {
        let mut scheduled = draft();
        scheduled.publish(Some(later(60)), now()).unwrap();

        assert_eq!(
            invalid_field(scheduled.expire(Some(now()), now()).unwrap_err()),
            "expires_at"
        );
        assert_eq!(
            invalid_field(scheduled.expire(Some(later(60)), now()).unwrap_err()),
            "expires_at"
        );
        assert!(scheduled.expires_at.is_none());

        scheduled.expire(Some(later(61)), now()).unwrap();
        assert_eq!(scheduled.expires_at, Some(later(61)));

        scheduled.expire(None, now()).unwrap();
        assert!(scheduled.expires_at.is_none());
    }
}
