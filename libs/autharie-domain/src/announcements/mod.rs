pub mod commands;
pub mod ports;
pub mod service;

use std::{fmt, str::FromStr};

use chrono::{DateTime, Utc};
use serde::Serialize;
use thiserror::Error;
use url::Url;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::CoreError;

pub const MAX_TITLE_LENGTH: usize = 120;
pub const MAX_BODY_LENGTH: usize = 2000;
pub const MAX_LINK_LENGTH: usize = 500;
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
}

impl AnnouncementError {
    fn invalid(field: &'static str, reason: impl Into<String>) -> Self {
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

fn trimmed_within(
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct AnnouncementTitle(String);

impl AnnouncementTitle {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&str> for AnnouncementTitle {
    type Error = AnnouncementError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        trimmed_within("title", value, MAX_TITLE_LENGTH).map(Self)
    }
}

impl TryFrom<String> for AnnouncementTitle {
    type Error = AnnouncementError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::try_from(value.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct AnnouncementBody(String);

impl AnnouncementBody {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&str> for AnnouncementBody {
    type Error = AnnouncementError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        trimmed_within("body", value, MAX_BODY_LENGTH).map(Self)
    }
}

impl TryFrom<String> for AnnouncementBody {
    type Error = AnnouncementError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::try_from(value.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct AnnouncementLink(String);

impl AnnouncementLink {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&str> for AnnouncementLink {
    type Error = AnnouncementError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        let value = trimmed_within("link", value, MAX_LINK_LENGTH)?;

        let parsed = Url::parse(&value)
            .map_err(|_| AnnouncementError::invalid("link", "must be an absolute https URL"))?;

        let after_scheme = value.get("https://".len()..).unwrap_or_default();
        let has_authority = value.starts_with("https://") && !after_scheme.starts_with('/');

        if !has_authority || parsed.host_str().is_none_or(str::is_empty) {
            return Err(AnnouncementError::invalid(
                "link",
                "must be an absolute https URL",
            ));
        }

        Ok(Self(value))
    }
}

impl TryFrom<String> for AnnouncementLink {
    type Error = AnnouncementError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::try_from(value.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnnouncementStatus {
    Draft,
    Published,
}

impl AnnouncementStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Published => "published",
        }
    }
}

impl fmt::Display for AnnouncementStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AnnouncementStatus {
    type Err = CoreError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "draft" => Ok(Self::Draft),
            "published" => Ok(Self::Published),
            other => Err(CoreError::InternalError(format!(
                "unknown announcement status '{other}'"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announcement {
    pub id: AnnouncementId,
    pub title: AnnouncementTitle,
    pub body: AnnouncementBody,
    pub link: Option<AnnouncementLink>,
    pub status: AnnouncementStatus,
    pub published_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Announcement {
    pub fn draft(
        id: AnnouncementId,
        title: AnnouncementTitle,
        body: AnnouncementBody,
        link: Option<AnnouncementLink>,
        at: DateTime<Utc>,
    ) -> Self {
        Self {
            id,
            title,
            body,
            link,
            status: AnnouncementStatus::Draft,
            published_at: None,
            created_at: at,
            updated_at: at,
        }
    }

    pub fn publish(&mut self, at: DateTime<Utc>) -> Result<(), AnnouncementError> {
        if self.status == AnnouncementStatus::Published {
            return Err(AnnouncementError::AlreadyPublished { id: self.id });
        }

        self.status = AnnouncementStatus::Published;
        self.published_at = Some(at);
        self.updated_at = at;

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnouncementCursor(pub String);

impl AnnouncementCursor {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnouncementPage {
    pub announcements: Vec<Announcement>,
    pub next_cursor: Option<AnnouncementCursor>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invalid_field(error: AnnouncementError) -> &'static str {
        let AnnouncementError::Invalid { field, .. } = error else {
            panic!("not a bound violation: {error}");
        };
        field
    }

    #[test]
    fn a_title_is_trimmed() {
        let title = AnnouncementTitle::try_from("  Hello  ").unwrap();

        assert_eq!(title.as_str(), "Hello");
    }

    #[test]
    fn an_empty_or_blank_title_is_refused() {
        assert!(AnnouncementTitle::try_from("").is_err());
        assert!(AnnouncementTitle::try_from("   \n\t ").is_err());
    }

    #[test]
    fn a_title_of_exactly_120_characters_is_accepted_and_121_is_not() {
        assert!(AnnouncementTitle::try_from("a".repeat(120)).is_ok());
        assert!(AnnouncementTitle::try_from("a".repeat(121)).is_err());
    }

    #[test]
    fn the_limit_is_counted_after_trimming() {
        let padded = format!("  {}  ", "a".repeat(120));

        assert!(AnnouncementTitle::try_from(padded).is_ok());
    }

    #[test]
    fn a_title_counts_characters_not_bytes() {
        assert!(AnnouncementTitle::try_from("é".repeat(120)).is_ok());
        assert!(AnnouncementTitle::try_from("é".repeat(121)).is_err());
        assert!(AnnouncementTitle::try_from("日".repeat(120)).is_ok());
        assert!(AnnouncementTitle::try_from("🎉".repeat(121)).is_err());
    }

    #[test]
    fn a_body_keeps_its_line_breaks() {
        let body = AnnouncementBody::try_from("first\n\nsecond\nthird").unwrap();

        assert_eq!(body.as_str(), "first\n\nsecond\nthird");
    }

    #[test]
    fn an_empty_or_blank_body_is_refused() {
        assert!(AnnouncementBody::try_from("").is_err());
        assert!(AnnouncementBody::try_from(" \n \n ").is_err());
    }

    #[test]
    fn a_body_of_exactly_2000_characters_is_accepted_and_2001_is_not() {
        assert!(AnnouncementBody::try_from("a".repeat(2000)).is_ok());
        assert!(AnnouncementBody::try_from("a".repeat(2001)).is_err());
    }

    #[test]
    fn a_body_counts_characters_not_bytes() {
        assert!(AnnouncementBody::try_from("é".repeat(2000)).is_ok());
        assert!(AnnouncementBody::try_from("é".repeat(2001)).is_err());
        assert!(AnnouncementBody::try_from("🎉".repeat(2000)).is_ok());
    }

    #[test]
    fn a_body_is_not_interpreted() {
        let body = AnnouncementBody::try_from("<b>bold</b>").unwrap();

        assert_eq!(body.as_str(), "<b>bold</b>");
    }

    #[test]
    fn an_https_link_is_accepted() {
        let link = AnnouncementLink::try_from("https://autharie.fr/docs?a=1#b").unwrap();

        assert_eq!(link.as_str(), "https://autharie.fr/docs?a=1#b");
    }

    #[test]
    fn a_link_that_is_not_absolute_https_is_refused() {
        for value in [
            "",
            "   ",
            "http://autharie.fr",
            "ftp://autharie.fr",
            "javascript:alert(1)",
            "//autharie.fr",
            "/docs",
            "autharie.fr",
            "https://",
            "https:///path",
            "https://exa mple.com",
        ] {
            assert!(AnnouncementLink::try_from(value).is_err(), "{value:?}");
        }
    }

    #[test]
    fn a_link_of_exactly_500_characters_is_accepted_and_501_is_not() {
        let prefix = "https://autharie.fr/";
        let at_limit = format!("{prefix}{}", "a".repeat(500 - prefix.len()));
        let over = format!("{at_limit}a");

        assert_eq!(at_limit.chars().count(), 500);
        assert!(AnnouncementLink::try_from(at_limit).is_ok());
        assert!(AnnouncementLink::try_from(over).is_err());
    }

    #[test]
    fn a_link_counts_characters_not_bytes() {
        let prefix = "https://autharie.fr/";
        let at_limit = format!("{prefix}{}", "é".repeat(500 - prefix.len()));
        let over = format!("{at_limit}é");

        assert!(at_limit.len() > 500);
        assert!(AnnouncementLink::try_from(at_limit).is_ok());
        assert!(AnnouncementLink::try_from(over).is_err());
    }

    #[test]
    fn a_refusal_names_the_field() {
        assert_eq!(
            invalid_field(AnnouncementTitle::try_from("").unwrap_err()),
            "title"
        );
        assert_eq!(
            invalid_field(AnnouncementBody::try_from("").unwrap_err()),
            "body"
        );
        assert_eq!(
            invalid_field(AnnouncementLink::try_from("http://a.fr").unwrap_err()),
            "link"
        );
        assert!(
            AnnouncementTitle::try_from("")
                .unwrap_err()
                .to_string()
                .starts_with("title:")
        );
    }

    #[test]
    fn a_status_round_trips_through_its_name() {
        for status in [AnnouncementStatus::Draft, AnnouncementStatus::Published] {
            assert_eq!(
                status.to_string().parse::<AnnouncementStatus>().unwrap(),
                status
            );
        }
        assert!("archived".parse::<AnnouncementStatus>().is_err());
    }

    #[test]
    fn the_status_on_the_wire_is_the_status_in_the_column() {
        assert_eq!(
            serde_json::to_value(AnnouncementStatus::Published).unwrap(),
            serde_json::Value::String("published".to_string())
        );
    }

    fn draft() -> Announcement {
        Announcement::draft(
            AnnouncementId(Uuid::from_u128(1)),
            AnnouncementTitle::try_from("t").unwrap(),
            AnnouncementBody::try_from("b").unwrap(),
            None,
            Utc::now(),
        )
    }

    #[test]
    fn a_new_announcement_is_a_draft_without_a_publication_date() {
        let announcement = draft();

        assert_eq!(announcement.status, AnnouncementStatus::Draft);
        assert!(announcement.published_at.is_none());
    }

    #[test]
    fn publishing_sets_the_date_once() {
        let mut announcement = draft();
        let first = Utc::now();
        announcement.publish(first).unwrap();

        let again = announcement.publish(first + chrono::Duration::seconds(5));

        assert!(matches!(
            again,
            Err(AnnouncementError::AlreadyPublished { .. })
        ));
        assert_eq!(announcement.published_at, Some(first));
        assert_eq!(announcement.status, AnnouncementStatus::Published);
    }
}
