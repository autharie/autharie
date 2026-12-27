use chrono::{DateTime, Utc};
use std::str::FromStr;

use super::{
    Action, ActionLabel, ActionTarget, AnnouncementCursor, AnnouncementError, AnnouncementLink,
    Audience, ConsolePage, DEFAULT_PAGE_SIZE, MAX_PAGE_SIZE, Point, Points,
};
use crate::organisation::OrganisationId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListAnnouncementsCommand {
    pub cursor: Option<AnnouncementCursor>,
    pub limit: usize,
}

impl ListAnnouncementsCommand {
    pub fn new(limit: Option<usize>) -> Self {
        Self {
            cursor: None,
            limit: limit.unwrap_or(DEFAULT_PAGE_SIZE).clamp(1, MAX_PAGE_SIZE),
        }
    }

    pub fn with_cursor(mut self, cursor: AnnouncementCursor) -> Self {
        self.cursor = Some(cursor);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointInput {
    pub icon: String,
    pub title: String,
    pub text: String,
}

impl TryFrom<Vec<PointInput>> for Points {
    type Error = AnnouncementError;

    fn try_from(points: Vec<PointInput>) -> Result<Self, Self::Error> {
        points
            .iter()
            .map(|point| Point::parse(&point.icon, &point.title, &point.text))
            .collect::<Result<Vec<_>, _>>()?
            .try_into()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionTargetInput {
    Url(String),
    Page(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionInput {
    pub label: String,
    pub target: ActionTargetInput,
}

impl TryFrom<ActionInput> for Action {
    type Error = AnnouncementError;

    fn try_from(action: ActionInput) -> Result<Self, Self::Error> {
        Ok(Self {
            label: ActionLabel::from_str(action.label.as_str())?,
            target: match action.target {
                ActionTargetInput::Url(url) => {
                    ActionTarget::Url(AnnouncementLink::from_str(url.as_str())?)
                }
                ActionTargetInput::Page(page) => {
                    ActionTarget::Page(ConsolePage::from_str(page.as_str())?)
                }
            },
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudienceInput {
    Everyone,
    Organisations(Vec<OrganisationId>),
}

impl TryFrom<AudienceInput> for Audience {
    type Error = AnnouncementError;

    fn try_from(audience: AudienceInput) -> Result<Self, Self::Error> {
        match audience {
            AudienceInput::Everyone => Ok(Self::Everyone),
            AudienceInput::Organisations(ids) => Self::organisations(ids),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateAnnouncementCommand {
    pub title: String,
    pub category: String,
    pub important: bool,
    pub points: Vec<PointInput>,
    pub action: Option<ActionInput>,
    pub audience: AudienceInput,
    pub expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateAnnouncementCommand {
    pub title: Option<String>,
    pub category: Option<String>,
    pub important: Option<bool>,
    pub points: Option<Vec<PointInput>>,
    pub action: Option<Option<ActionInput>>,
    pub audience: Option<AudienceInput>,
    pub expires_at: Option<Option<DateTime<Utc>>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_size_defaults_to_twenty() {
        assert_eq!(ListAnnouncementsCommand::new(None).limit, 20);
    }

    #[test]
    fn the_page_size_stays_between_one_and_fifty() {
        assert_eq!(ListAnnouncementsCommand::new(Some(0)).limit, 1);
        assert_eq!(ListAnnouncementsCommand::new(Some(50)).limit, 50);
        assert_eq!(ListAnnouncementsCommand::new(Some(51)).limit, 50);
    }

    #[test]
    fn the_first_invalid_point_refuses_the_whole_list() {
        let point = |icon: &str| PointInput {
            icon: icon.to_string(),
            title: "t".to_string(),
            text: "t".to_string(),
        };

        let refused = Points::try_from(vec![point("star"), point("unicorn")]).unwrap_err();

        assert!(matches!(
            refused,
            AnnouncementError::Invalid {
                field: "points.icon",
                ..
            }
        ));
    }

    #[test]
    fn an_action_input_is_parsed_by_its_target_kind() {
        let action = |target| ActionInput {
            label: "Open".to_string(),
            target,
        };

        assert!(matches!(
            Action::try_from(action(ActionTargetInput::Url("https://a.fr".to_string()))),
            Ok(Action {
                target: ActionTarget::Url(_),
                ..
            })
        ));
        assert!(matches!(
            Action::try_from(action(ActionTargetInput::Page(
                "deployment.backups".to_string()
            ))),
            Ok(Action {
                target: ActionTarget::Page(_),
                ..
            })
        ));
        assert!(
            Action::try_from(action(ActionTargetInput::Page("https://a.fr".to_string()))).is_err()
        );
        assert!(
            Action::try_from(action(ActionTargetInput::Url(
                "deployment.backups".to_string()
            )))
            .is_err()
        );
    }
}
