//! What CloudNativePG says about WAL archiving, carried onto the instance.
//!
//! A database that cannot archive keeps every WAL segment it could not ship,
//! and the volume fills: in about a day for 5 GiB, in under five hours for
//! 1 GiB (ADR 0023). CloudNativePG knows within a minute and says so on its
//! `Cluster`, where nobody looks.

use autharie_crds::common::constants::CONDITION_ARCHIVING_HEALTHY;
use autharie_crds::common::types::{Condition, ConditionStatus};
use chrono::{DateTime, Duration, Utc};
use serde_json::Value;

const CNPG_CONDITION: &str = "ContinuousArchiving";
const DEFAULT_REASON: &str = "ContinuousArchivingFailing";
const DEFAULT_MESSAGE: &str = "WAL archiving fails";
const MESSAGE_LIMIT: usize = 512;

/// One failed upload is an object store hiccup that the next one usually
/// clears. A quarter of an hour is a configuration that is wrong, and still
/// leaves about four hours before the smallest volume is full.
pub const FAILING_FOR: Duration = Duration::minutes(15);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivingFailure {
    pub reason: String,
    pub message: String,
}

/// The failure the `ContinuousArchiving` condition of a CloudNativePG
/// `Cluster` status reports, once it has said `False` for [`FAILING_FOR`].
/// `True`, `Unknown` or no condition at all is no failure. A condition
/// without a readable transition time counts as failing for long enough:
/// a failure must not hide behind a missing timestamp.
pub fn archiving_failure(
    cluster_status: Option<&Value>,
    now: DateTime<Utc>,
) -> Option<ArchivingFailure> {
    let condition = cluster_status?
        .get("conditions")?
        .as_array()?
        .iter()
        .find(|condition| condition.get("type").and_then(Value::as_str) == Some(CNPG_CONDITION))?;

    if condition.get("status").and_then(Value::as_str) != Some("False") {
        return None;
    }

    let since = condition
        .get("lastTransitionTime")
        .and_then(Value::as_str)
        .and_then(|at| DateTime::parse_from_rfc3339(at).ok());
    if since.is_some_and(|since| now - since.with_timezone(&Utc) < FAILING_FOR) {
        return None;
    }

    let text = |field: &str| {
        condition
            .get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };

    Some(ArchivingFailure {
        reason: text("reason").unwrap_or(DEFAULT_REASON).to_string(),
        message: truncated(text("message").unwrap_or(DEFAULT_MESSAGE)),
    })
}

fn truncated(message: &str) -> String {
    match message.char_indices().nth(MESSAGE_LIMIT) {
        Some((at, _)) => format!("{}…", &message[..at]),
        None => message.to_string(),
    }
}

/// Sets the instance's `WalArchiving` condition to `False` for a failure, or
/// removes it when there is none.
///
/// A failure with the same reason keeps the time it started: a fresh time on
/// every reconcile would make each status write a change, and each change
/// another reconcile.
pub fn with_archiving(
    conditions: &mut Vec<Condition>,
    failure: Option<&ArchivingFailure>,
    now: &str,
) {
    let since = failure.and_then(|failure| {
        conditions
            .iter()
            .find(|condition| {
                condition.condition_type == CONDITION_ARCHIVING_HEALTHY
                    && condition.status == ConditionStatus::False
                    && condition.reason.as_deref() == Some(failure.reason.as_str())
            })
            .map(|condition| condition.last_transition_time.clone())
    });

    conditions.retain(|condition| condition.condition_type != CONDITION_ARCHIVING_HEALTHY);

    if let Some(failure) = failure {
        conditions.push(Condition {
            condition_type: CONDITION_ARCHIVING_HEALTHY.to_string(),
            status: ConditionStatus::False,
            last_transition_time: since.unwrap_or_else(|| now.to_string()),
            reason: Some(failure.reason.clone()),
            message: Some(failure.message.clone()),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cluster_status(status: &str) -> Value {
        json!({
            "conditions": [
                { "type": "Ready", "status": "True" },
                {
                    "type": "ContinuousArchiving",
                    "status": status,
                    "reason": "ContinuousArchivingFailing",
                    "message": "unexpected failure invoking barman-cloud-wal-archive: exit status 4",
                    "lastTransitionTime": "2026-12-20T09:00:00Z"
                }
            ]
        })
    }

    fn now() -> DateTime<Utc> {
        "2026-12-20T10:00:00Z".parse().unwrap()
    }

    fn failing_since(at: &str) -> Value {
        json!({
            "conditions": [{
                "type": "ContinuousArchiving",
                "status": "False",
                "reason": "ContinuousArchivingFailing",
                "message": "exit status 4",
                "lastTransitionTime": at
            }]
        })
    }

    #[test]
    fn a_failure_younger_than_a_quarter_of_an_hour_is_not_reported_yet() {
        assert_eq!(
            archiving_failure(Some(&failing_since("2026-12-20T09:46:00Z")), now()),
            None
        );
    }

    /// @spec-dhalert-11
    #[test]
    fn a_failure_of_a_quarter_of_an_hour_is_reported() {
        assert_eq!(
            archiving_failure(Some(&failing_since("2026-12-20T09:45:00Z")), now()),
            Some(failure("ContinuousArchivingFailing", "exit status 4"))
        );
    }

    fn failure(reason: &str, message: &str) -> ArchivingFailure {
        ArchivingFailure {
            reason: reason.to_string(),
            message: message.to_string(),
        }
    }

    #[test]
    fn a_false_continuous_archiving_is_a_failure_with_its_reason_and_message() {
        assert_eq!(
            archiving_failure(Some(&cluster_status("False")), now()),
            Some(failure(
                "ContinuousArchivingFailing",
                "unexpected failure invoking barman-cloud-wal-archive: exit status 4"
            ))
        );
    }

    #[test]
    fn a_true_or_unknown_continuous_archiving_is_no_failure() {
        for status in ["True", "Unknown"] {
            assert_eq!(
                archiving_failure(Some(&cluster_status(status)), now()),
                None
            );
        }
    }

    #[test]
    fn a_cluster_without_the_condition_is_no_failure() {
        for status in [
            None,
            Some(json!({})),
            Some(json!({ "conditions": [{ "type": "Ready", "status": "False" }] })),
        ] {
            assert_eq!(
                archiving_failure(status.as_ref(), now()),
                None,
                "{status:?}"
            );
        }
    }

    #[test]
    fn a_failure_without_reason_or_message_still_reads() {
        let status = json!({
            "conditions": [{ "type": "ContinuousArchiving", "status": "False", "message": "  " }]
        });

        assert_eq!(
            archiving_failure(Some(&status), now()),
            Some(failure("ContinuousArchivingFailing", "WAL archiving fails"))
        );
    }

    #[test]
    fn a_long_message_is_cut() {
        let long = "é".repeat(2000);
        let status = json!({
            "conditions": [{ "type": "ContinuousArchiving", "status": "False", "message": long }]
        });

        let message = archiving_failure(Some(&status), now()).unwrap().message;

        assert_eq!(message.chars().count(), MESSAGE_LIMIT + 1);
        assert!(message.ends_with('…'));
    }

    fn ready() -> Condition {
        Condition {
            condition_type: "Ready".to_string(),
            status: ConditionStatus::True,
            last_transition_time: "t0".to_string(),
            reason: None,
            message: None,
        }
    }

    #[test]
    fn a_failure_sets_the_condition_next_to_the_others() {
        let mut conditions = vec![ready()];

        with_archiving(&mut conditions, Some(&failure("Failing", "exit 4")), "t1");

        assert_eq!(conditions.len(), 2);
        assert_eq!(conditions[0], ready());
        assert_eq!(conditions[1].condition_type, "ArchivingHealthy");
        assert_eq!(conditions[1].status, ConditionStatus::False);
        assert_eq!(conditions[1].reason.as_deref(), Some("Failing"));
        assert_eq!(conditions[1].message.as_deref(), Some("exit 4"));
        assert_eq!(conditions[1].last_transition_time, "t1");
    }

    #[test]
    fn the_same_failure_again_keeps_when_it_started() {
        let mut conditions = Vec::new();
        with_archiving(&mut conditions, Some(&failure("Failing", "exit 4")), "t1");
        let first = conditions.clone();

        with_archiving(&mut conditions, Some(&failure("Failing", "exit 4")), "t2");

        assert_eq!(conditions, first);
    }

    #[test]
    fn a_new_message_for_the_same_reason_keeps_when_it_started() {
        let mut conditions = Vec::new();
        with_archiving(&mut conditions, Some(&failure("Failing", "exit 4")), "t1");

        with_archiving(&mut conditions, Some(&failure("Failing", "exit 1")), "t2");

        assert_eq!(conditions[0].message.as_deref(), Some("exit 1"));
        assert_eq!(conditions[0].last_transition_time, "t1");
    }

    #[test]
    fn a_different_reason_starts_a_new_transition() {
        let mut conditions = Vec::new();
        with_archiving(&mut conditions, Some(&failure("Failing", "exit 4")), "t1");

        with_archiving(&mut conditions, Some(&failure("Other", "exit 4")), "t2");

        assert_eq!(conditions[0].last_transition_time, "t2");
    }

    #[test]
    fn archiving_back_to_work_clears_the_condition_only() {
        let mut conditions = vec![ready()];
        with_archiving(&mut conditions, Some(&failure("Failing", "exit 4")), "t1");

        with_archiving(&mut conditions, None, "t2");

        assert_eq!(conditions, vec![ready()]);
    }
}
