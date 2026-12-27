pub mod commands;
pub mod ports;
pub mod service;

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{deployments::DeploymentId, organisation::OrganisationId};

pub use commands::CreateExitSurveyCommand;

pub const MAX_COMMENT_CHARACTERS: usize = 1000;
pub const RECENT_SURVEYS: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ExitSurveyError {
    #[error("{field}: {reason}")]
    Invalid { field: &'static str, reason: String },
}

impl ExitSurveyError {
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
pub struct ExitSurveyId(pub Uuid);

impl fmt::Display for ExitSurveyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ExitReason {
    ProjectFinished,
    TooExpensive,
    FeatureMissing,
    TechnicalProblems,
    MovingAway,
    Other,
}

impl ExitReason {
    pub const ALL: [Self; 6] = [
        Self::ProjectFinished,
        Self::TooExpensive,
        Self::FeatureMissing,
        Self::TechnicalProblems,
        Self::MovingAway,
        Self::Other,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ProjectFinished => "project_finished",
            Self::TooExpensive => "too_expensive",
            Self::FeatureMissing => "feature_missing",
            Self::TechnicalProblems => "technical_problems",
            Self::MovingAway => "moving_away",
            Self::Other => "other",
        }
    }
}

impl fmt::Display for ExitReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ExitReason {
    type Err = ExitSurveyError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|reason| reason.as_str() == value)
            .ok_or_else(|| {
                ExitSurveyError::invalid(
                    "reason",
                    format!(
                        "must be one of {}",
                        Self::ALL.map(|reason| reason.as_str()).join(", ")
                    ),
                )
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, ToSchema)]
#[serde(transparent)]
#[schema(value_type = u8)]
pub struct ExitScore(u8);

impl ExitScore {
    pub fn get(self) -> u8 {
        self.0
    }
}

impl TryFrom<i64> for ExitScore {
    type Error = ExitSurveyError;

    fn try_from(value: i64) -> Result<Self, Self::Error> {
        match u8::try_from(value) {
            Ok(score @ 1..=5) => Ok(Self(score)),
            _ => Err(ExitSurveyError::invalid("score", "must be between 1 and 5")),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ExitComment(String);

impl ExitComment {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn from_stored(value: String) -> Self {
        Self(value)
    }

    pub fn parse(value: &str) -> Result<Option<Self>, ExitSurveyError> {
        let value = value.trim();

        if value.is_empty() {
            return Ok(None);
        }
        if value.chars().count() > MAX_COMMENT_CHARACTERS {
            return Err(ExitSurveyError::invalid(
                "comment",
                format!("must hold at most {MAX_COMMENT_CHARACTERS} characters"),
            ));
        }
        if value.chars().any(|c| c.is_control() && c != '\n') {
            return Err(ExitSurveyError::invalid(
                "comment",
                "must not hold control characters other than line breaks",
            ));
        }

        Ok(Some(Self(value.to_string())))
    }
}

impl fmt::Debug for ExitComment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ExitComment(..)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitSurvey {
    pub id: ExitSurveyId,
    pub organisation_id: OrganisationId,
    pub deployment_id: Option<DeploymentId>,
    pub reason: ExitReason,
    pub score: Option<ExitScore>,
    pub comment: Option<ExitComment>,
    pub created_at: DateTime<Utc>,
}

impl ExitSurvey {
    pub fn record(
        id: ExitSurveyId,
        organisation_id: OrganisationId,
        command: &CreateExitSurveyCommand,
        at: DateTime<Utc>,
    ) -> Result<Self, ExitSurveyError> {
        Ok(Self {
            id,
            organisation_id,
            deployment_id: command.deployment_id,
            reason: ExitReason::from_str(command.reason.as_str())?,
            score: command.score.map(ExitScore::try_from).transpose()?,
            comment: command
                .comment
                .as_deref()
                .map(ExitComment::parse)
                .transpose()?
                .flatten(),
            created_at: at,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct ReasonCount {
    pub reason: ExitReason,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExitSurveySummary {
    pub total: u64,
    pub average_score: Option<f64>,
    pub reasons: Vec<ReasonCount>,
    pub recent: Vec<ExitSurvey>,
}

impl ExitSurveySummary {
    pub fn assemble(
        counts: &[ReasonCount],
        average_score: Option<f64>,
        recent: Vec<ExitSurvey>,
    ) -> Self {
        let mut reasons: Vec<ReasonCount> = ExitReason::ALL
            .into_iter()
            .map(|reason| ReasonCount {
                reason,
                count: counts
                    .iter()
                    .filter(|counted| counted.reason == reason)
                    .map(|counted| counted.count)
                    .sum(),
            })
            .collect();
        reasons.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then(a.reason.as_str().cmp(b.reason.as_str()))
        });

        Self {
            total: reasons.iter().map(|counted| counted.count).sum(),
            average_score: average_score.map(|mean| (mean * 100.0).round() / 100.0),
            reasons,
            recent,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(reason: &str, score: Option<i64>, comment: Option<&str>) -> CreateExitSurveyCommand {
        CreateExitSurveyCommand {
            deployment_id: None,
            reason: reason.to_string(),
            score,
            comment: comment.map(str::to_string),
        }
    }

    fn record(command: &CreateExitSurveyCommand) -> Result<ExitSurvey, ExitSurveyError> {
        ExitSurvey::record(
            ExitSurveyId(Uuid::nil()),
            OrganisationId(Uuid::nil()),
            command,
            Utc::now(),
        )
    }

    fn survey_of(reason: ExitReason) -> ExitSurvey {
        ExitSurvey {
            id: ExitSurveyId(Uuid::nil()),
            organisation_id: OrganisationId(Uuid::nil()),
            deployment_id: None,
            reason,
            score: None,
            comment: None,
            created_at: Utc::now(),
        }
    }

    #[test]
    fn every_reason_round_trips_through_its_code() {
        for reason in ExitReason::ALL {
            assert_eq!(ExitReason::from_str(reason.as_str()), Ok(reason));
        }
    }

    #[test]
    fn the_codes_are_the_ones_the_database_and_the_api_use() {
        let codes: Vec<_> = ExitReason::ALL.iter().map(ExitReason::as_str).collect();

        assert_eq!(
            codes,
            [
                "project_finished",
                "too_expensive",
                "feature_missing",
                "technical_problems",
                "moving_away",
                "other"
            ]
        );
        for reason in ExitReason::ALL {
            assert_eq!(
                serde_json::to_value(reason).unwrap(),
                serde_json::json!(reason.as_str())
            );
        }
    }

    #[test]
    fn a_label_or_an_unknown_code_is_not_a_reason() {
        for refused in ["Too expensive", "", "OTHER", "price"] {
            assert!(
                matches!(
                    ExitReason::from_str(refused),
                    Err(ExitSurveyError::Invalid {
                        field: "reason",
                        ..
                    })
                ),
                "{refused}"
            );
        }
    }

    #[test]
    fn a_score_is_between_one_and_five() {
        for score in 1..=5 {
            assert_eq!(ExitScore::try_from(score).unwrap().get() as i64, score);
        }
        for refused in [i64::MIN, -1, 0, 6, 256, i64::MAX] {
            assert!(
                matches!(
                    ExitScore::try_from(refused),
                    Err(ExitSurveyError::Invalid { field: "score", .. })
                ),
                "{refused}"
            );
        }
    }

    #[test]
    fn a_comment_is_trimmed_and_nothing_means_absent() {
        assert_eq!(ExitComment::parse("   \n ").unwrap(), None);
        assert_eq!(
            ExitComment::parse("  too slow\nand dear ")
                .unwrap()
                .unwrap()
                .as_str(),
            "too slow\nand dear"
        );
    }

    #[test]
    fn a_comment_holds_at_most_a_thousand_characters() {
        assert!(ExitComment::parse(&"é".repeat(1000)).unwrap().is_some());
        assert!(matches!(
            ExitComment::parse(&"é".repeat(1001)),
            Err(ExitSurveyError::Invalid {
                field: "comment",
                ..
            })
        ));
    }

    #[test]
    fn a_comment_refuses_control_characters_except_the_line_break() {
        for refused in ["a\tb", "a\rb", "a\u{0}b", "a\u{1b}[0m", "a\u{85}b"] {
            assert!(
                matches!(
                    ExitComment::parse(refused),
                    Err(ExitSurveyError::Invalid {
                        field: "comment",
                        ..
                    })
                ),
                "{refused:?}"
            );
        }
        assert!(ExitComment::parse("a\nb").unwrap().is_some());
    }

    #[test]
    fn a_valid_command_becomes_a_survey() {
        let survey = record(&command("moving_away", Some(4), Some(" ok "))).unwrap();

        assert_eq!(survey.reason, ExitReason::MovingAway);
        assert_eq!(survey.score.unwrap().get(), 4);
        assert_eq!(survey.comment.unwrap().as_str(), "ok");
    }

    #[test]
    fn a_command_with_only_a_reason_is_valid() {
        let survey = record(&command("other", None, None)).unwrap();

        assert_eq!(survey.score, None);
        assert_eq!(survey.comment, None);
    }

    #[test]
    fn the_first_bad_field_is_named() {
        assert!(matches!(
            record(&command("nope", Some(3), None)),
            Err(ExitSurveyError::Invalid {
                field: "reason",
                ..
            })
        ));
        assert!(matches!(
            record(&command("other", Some(0), None)),
            Err(ExitSurveyError::Invalid { field: "score", .. })
        ));
        assert!(matches!(
            record(&command("other", None, Some("a\tb"))),
            Err(ExitSurveyError::Invalid {
                field: "comment",
                ..
            })
        ));
    }

    #[test]
    fn no_debug_output_holds_the_comment_nor_an_error_message() {
        let secret = "my-secret-remark";
        let asked = command("other", None, Some(secret));
        let survey = record(&asked).unwrap();
        let refused = record(&command(
            "other",
            None,
            Some(&format!("{secret}\t{secret}")),
        ))
        .unwrap_err();

        for shown in [
            format!("{asked:?}"),
            format!("{survey:?}"),
            format!("{refused:?}"),
            refused.to_string(),
        ] {
            assert!(!shown.contains(secret), "{shown}");
        }
    }

    #[test]
    fn the_summary_lists_every_reason_with_zeros_most_counted_first_then_by_code() {
        let summary = ExitSurveySummary::assemble(
            &[
                ReasonCount {
                    reason: ExitReason::Other,
                    count: 2,
                },
                ReasonCount {
                    reason: ExitReason::TooExpensive,
                    count: 5,
                },
                ReasonCount {
                    reason: ExitReason::MovingAway,
                    count: 2,
                },
            ],
            Some(3.456),
            vec![survey_of(ExitReason::Other)],
        );

        let order: Vec<_> = summary
            .reasons
            .iter()
            .map(|counted| (counted.reason.as_str(), counted.count))
            .collect();
        assert_eq!(
            order,
            [
                ("too_expensive", 5),
                ("moving_away", 2),
                ("other", 2),
                ("feature_missing", 0),
                ("project_finished", 0),
                ("technical_problems", 0),
            ]
        );
        assert_eq!(summary.total, 9);
        assert_eq!(summary.average_score, Some(3.46));
        assert_eq!(summary.recent.len(), 1);
    }

    #[test]
    fn an_empty_summary_has_six_zeros_and_no_average() {
        let summary = ExitSurveySummary::assemble(&[], None, vec![]);

        assert_eq!(summary.total, 0);
        assert_eq!(summary.average_score, None);
        assert_eq!(summary.reasons.len(), 6);
        assert!(summary.reasons.iter().all(|counted| counted.count == 0));
    }
}
