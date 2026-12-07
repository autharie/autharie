use std::{fmt, str::FromStr};

use serde::Serialize;
use url::Url;
use utoipa::ToSchema;

use super::{AnnouncementError, trimmed_within};
use crate::organisation::OrganisationId;

pub const MAX_POINTS: usize = 6;
pub const MAX_POINT_TITLE_LENGTH: usize = 60;
pub const MAX_POINT_TEXT_LENGTH: usize = 240;
pub const MAX_ACTION_LABEL_LENGTH: usize = 30;
pub const MAX_LINK_LENGTH: usize = 500;
pub const MAX_PAGE_LENGTH: usize = 60;
pub const MAX_AUDIENCE_ORGANISATIONS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnnouncementCategory {
    New,
    Improvement,
    Fix,
    Maintenance,
}

impl AnnouncementCategory {
    pub const ALL: [Self; 4] = [Self::New, Self::Improvement, Self::Fix, Self::Maintenance];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Improvement => "improvement",
            Self::Fix => "fix",
            Self::Maintenance => "maintenance",
        }
    }
}

impl fmt::Display for AnnouncementCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AnnouncementCategory {
    type Err = AnnouncementError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|category| category.as_str() == value)
            .ok_or_else(|| {
                AnnouncementError::invalid("category", format!("'{value}' is not a category"))
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnnouncementIcon {
    Plug,
    Sparkles,
    Rocket,
    Chart,
    Bell,
    Calendar,
    Document,
    Users,
    Shield,
    Bolt,
    Image,
    Message,
    Settings,
    Map,
    Wrench,
    Star,
}

impl AnnouncementIcon {
    pub const ALL: [Self; 16] = [
        Self::Plug,
        Self::Sparkles,
        Self::Rocket,
        Self::Chart,
        Self::Bell,
        Self::Calendar,
        Self::Document,
        Self::Users,
        Self::Shield,
        Self::Bolt,
        Self::Image,
        Self::Message,
        Self::Settings,
        Self::Map,
        Self::Wrench,
        Self::Star,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Plug => "plug",
            Self::Sparkles => "sparkles",
            Self::Rocket => "rocket",
            Self::Chart => "chart",
            Self::Bell => "bell",
            Self::Calendar => "calendar",
            Self::Document => "document",
            Self::Users => "users",
            Self::Shield => "shield",
            Self::Bolt => "bolt",
            Self::Image => "image",
            Self::Message => "message",
            Self::Settings => "settings",
            Self::Map => "map",
            Self::Wrench => "wrench",
            Self::Star => "star",
        }
    }
}

impl fmt::Display for AnnouncementIcon {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AnnouncementIcon {
    type Err = AnnouncementError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|icon| icon.as_str() == value)
            .ok_or_else(|| {
                AnnouncementError::invalid("points.icon", format!("'{value}' is not an icon"))
            })
    }
}

macro_rules! bounded_text {
    ($name:ident, $field:literal, $max:expr) => {
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct $name(String);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<&str> for $name {
            type Error = AnnouncementError;

            fn try_from(value: &str) -> Result<Self, Self::Error> {
                trimmed_within($field, value, $max).map(Self)
            }
        }
    };
}

bounded_text!(PointTitle, "points.title", MAX_POINT_TITLE_LENGTH);
bounded_text!(PointText, "points.text", MAX_POINT_TEXT_LENGTH);
bounded_text!(ActionLabel, "action.label", MAX_ACTION_LABEL_LENGTH);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Point {
    pub icon: AnnouncementIcon,
    pub title: PointTitle,
    pub text: PointText,
}

impl Point {
    pub fn parse(icon: &str, title: &str, text: &str) -> Result<Self, AnnouncementError> {
        Ok(Self {
            icon: icon.parse()?,
            title: PointTitle::try_from(title)?,
            text: PointText::try_from(text)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Points(Vec<Point>);

impl Points {
    pub fn as_slice(&self) -> &[Point] {
        &self.0
    }
}

impl TryFrom<Vec<Point>> for Points {
    type Error = AnnouncementError;

    fn try_from(points: Vec<Point>) -> Result<Self, Self::Error> {
        if points.is_empty() || points.len() > MAX_POINTS {
            return Err(AnnouncementError::invalid(
                "points",
                format!("must hold between 1 and {MAX_POINTS} points"),
            ));
        }

        Ok(Self(points))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnouncementLink(String);

impl AnnouncementLink {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&str> for AnnouncementLink {
    type Error = AnnouncementError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        let refused = || AnnouncementError::invalid("action.url", "must be an absolute https URL");
        let value = trimmed_within("action.url", value, MAX_LINK_LENGTH)?;
        let parsed = Url::parse(&value).map_err(|_| refused())?;

        let after_scheme = value.get("https://".len()..).unwrap_or_default();
        let has_authority = value.starts_with("https://") && !after_scheme.starts_with('/');

        if !has_authority || parsed.host_str().is_none_or(str::is_empty) {
            return Err(refused());
        }

        Ok(Self(value))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsolePage(String);

impl ConsolePage {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<&str> for ConsolePage {
    type Error = AnnouncementError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        let value = trimmed_within("action.page", value, MAX_PAGE_LENGTH)?;
        let lowercase = |segment: &str| {
            !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_lowercase())
        };
        let hyphenated = |segment: &str| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'-')
        };

        let mut segments = value.split('.');
        let space = segments.next().is_some_and(lowercase);
        let rest: Vec<&str> = segments.collect();
        let named = (1..=3).contains(&rest.len()) && rest.into_iter().all(hyphenated);

        if !space || !named {
            return Err(AnnouncementError::invalid(
                "action.page",
                "must name a console page, like 'deployment.backups'",
            ));
        }

        Ok(Self(value))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionTarget {
    Url(AnnouncementLink),
    Page(ConsolePage),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub label: ActionLabel,
    pub target: ActionTarget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Audience {
    Everyone,
    Organisations(Vec<OrganisationId>),
}

impl Audience {
    pub fn organisations(
        ids: impl IntoIterator<Item = OrganisationId>,
    ) -> Result<Self, AnnouncementError> {
        let mut distinct: Vec<OrganisationId> = Vec::new();
        for id in ids {
            if !distinct.contains(&id) {
                distinct.push(id);
            }
        }

        if distinct.is_empty() || distinct.len() > MAX_AUDIENCE_ORGANISATIONS {
            return Err(AnnouncementError::invalid(
                "audience.organisation_ids",
                format!("must hold between 1 and {MAX_AUDIENCE_ORGANISATIONS} organisations"),
            ));
        }

        Ok(Self::Organisations(distinct))
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Everyone => "everyone",
            Self::Organisations(_) => "organisations",
        }
    }

    pub fn organisation_ids(&self) -> &[OrganisationId] {
        match self {
            Self::Everyone => &[],
            Self::Organisations(ids) => ids,
        }
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    fn invalid_field(error: AnnouncementError) -> &'static str {
        let AnnouncementError::Invalid { field, .. } = error else {
            panic!("not a bound violation: {error}");
        };
        field
    }

    fn point() -> Point {
        Point::parse("rocket", "Faster", "Deployments start sooner.").unwrap()
    }

    #[test]
    fn every_category_and_icon_round_trips_through_its_name() {
        for category in AnnouncementCategory::ALL {
            assert_eq!(category.as_str().parse(), Ok(category));
            assert_eq!(
                serde_json::to_value(category).unwrap(),
                serde_json::Value::String(category.as_str().to_string())
            );
        }
        for icon in AnnouncementIcon::ALL {
            assert_eq!(icon.as_str().parse(), Ok(icon));
            assert_eq!(
                serde_json::to_value(icon).unwrap(),
                serde_json::Value::String(icon.as_str().to_string())
            );
        }
    }

    #[test]
    fn an_unknown_category_or_icon_is_refused_naming_the_field() {
        assert_eq!(
            invalid_field("urgent".parse::<AnnouncementCategory>().unwrap_err()),
            "category"
        );
        assert_eq!(
            invalid_field("Rocket".parse::<AnnouncementIcon>().unwrap_err()),
            "points.icon"
        );
    }

    #[test]
    fn a_point_is_trimmed_and_bounded_in_characters() {
        let point = Point::parse("star", "  Title  ", "  Text\nover two lines  ").unwrap();

        assert_eq!(point.title.as_str(), "Title");
        assert_eq!(point.text.as_str(), "Text\nover two lines");
        assert!(Point::parse("star", &"é".repeat(60), &"🎉".repeat(240)).is_ok());
        assert_eq!(
            invalid_field(Point::parse("star", &"a".repeat(61), "t").unwrap_err()),
            "points.title"
        );
        assert_eq!(
            invalid_field(Point::parse("star", "t", &"a".repeat(241)).unwrap_err()),
            "points.text"
        );
        assert_eq!(
            invalid_field(Point::parse("star", "  ", "t").unwrap_err()),
            "points.title"
        );
        assert_eq!(
            invalid_field(Point::parse("star", "t", "\n").unwrap_err()),
            "points.text"
        );
    }

    #[test]
    fn an_announcement_holds_one_to_six_points() {
        assert_eq!(
            invalid_field(Points::try_from(Vec::<Point>::new()).unwrap_err()),
            "points"
        );
        assert!(Points::try_from(vec![point()]).is_ok());
        assert!(Points::try_from(vec![point(); 6]).is_ok());
        assert_eq!(
            invalid_field(Points::try_from(vec![point(); 7]).unwrap_err()),
            "points"
        );
    }

    #[test]
    fn points_keep_their_order() {
        let first = Point::parse("star", "first", "t").unwrap();
        let second = Point::parse("bell", "second", "t").unwrap();

        let points = Points::try_from(vec![first.clone(), second.clone()]).unwrap();

        assert_eq!(points.as_slice(), [first, second]);
    }

    #[test]
    fn an_action_label_holds_one_to_thirty_characters() {
        assert!(ActionLabel::try_from("a".repeat(30).as_str()).is_ok());
        assert_eq!(
            invalid_field(ActionLabel::try_from("a".repeat(31).as_str()).unwrap_err()),
            "action.label"
        );
        assert!(ActionLabel::try_from(" ").is_err());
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
            assert_eq!(
                invalid_field(AnnouncementLink::try_from(value).unwrap_err()),
                "action.url",
                "{value:?}"
            );
        }
    }

    #[test]
    fn a_link_of_exactly_500_characters_is_accepted_and_501_is_not() {
        let prefix = "https://autharie.fr/";
        let at_limit = format!("{prefix}{}", "é".repeat(500 - prefix.len()));
        let over = format!("{at_limit}é");

        assert!(at_limit.len() > 500);
        assert!(AnnouncementLink::try_from(at_limit.as_str()).is_ok());
        assert!(AnnouncementLink::try_from(over.as_str()).is_err());
    }

    #[test]
    fn a_console_page_is_a_dotted_lowercase_slug() {
        for value in [
            "organisation.deployments",
            "deployment.backups",
            "identity.agents.policies",
            "identity.sign-in.themes.editor",
        ] {
            assert!(ConsolePage::try_from(value).is_ok(), "{value:?}");
        }
        for value in [
            "",
            "deployment",
            "Deployment.backups",
            "deployment.Backups",
            "deployment..backups",
            ".backups",
            "deployment.",
            "deploy-ment.backups",
            "deployment.backups_old",
            "a.b.c.d.e",
            "/o/1/deployments",
            "https://autharie.fr",
            "deployment.backups?x=1",
        ] {
            assert_eq!(
                invalid_field(ConsolePage::try_from(value).unwrap_err()),
                "action.page",
                "{value:?}"
            );
        }
    }

    #[test]
    fn a_console_page_holds_at_most_sixty_characters() {
        let at_limit = format!("deployment.{}", "a".repeat(49));
        let over = format!("{at_limit}a");

        assert_eq!(at_limit.len(), 60);
        assert!(ConsolePage::try_from(at_limit.as_str()).is_ok());
        assert!(ConsolePage::try_from(over.as_str()).is_err());
    }

    #[test]
    fn an_audience_of_organisations_names_at_least_one_and_at_most_two_hundred() {
        let ids = |count: u128| (1..=count).map(|n| OrganisationId(Uuid::from_u128(n)));

        assert_eq!(
            invalid_field(Audience::organisations(ids(0)).unwrap_err()),
            "audience.organisation_ids"
        );
        assert!(Audience::organisations(ids(200)).is_ok());
        assert!(Audience::organisations(ids(201)).is_err());
    }

    #[test]
    fn an_audience_names_each_organisation_once() {
        let one = OrganisationId(Uuid::from_u128(1));
        let two = OrganisationId(Uuid::from_u128(2));

        let audience = Audience::organisations([one, two, one]).unwrap();

        assert_eq!(audience.organisation_ids(), [one, two]);
        assert_eq!(audience.kind(), "organisations");
        assert_eq!(Audience::Everyone.kind(), "everyone");
        assert!(Audience::Everyone.organisation_ids().is_empty());
    }
}
