//! Gives up, visibly, on an instance that never starts.
//!
//! Without a deadline an instance whose pods do not fit, whose image does not
//! exist or whose migrations fail stays `Deploying` for ever, and the control
//! plane keeps showing a creation in progress. `Failed` is not final: the
//! operator keeps reconciling, and an instance that starts late is reported
//! running like any other.
//!
//! Only the first start counts. An instance that has served once and stops
//! answering is an outage, which the reachability checks report.

use autharie_crds::common::constants::CONDITION_STARTED;
use autharie_crds::common::types::{Condition, ConditionStatus, Phase};
use autharie_crds::v1alpha::identity_instance::{IdentityInstanceSpec, IdentityInstanceStatus};
use chrono::{DateTime, Duration, Utc};

const REASON_STARTING: &str = "Starting";
const REASON_NEVER_STARTED: &str = "NeverStarted";

pub const DEADLINE: Duration = Duration::minutes(30);
/// Replaying an archive or a dump takes as long as its size asks for.
pub const RESTORE_DEADLINE: Duration = Duration::hours(6);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Obstacle {
    /// The migration Job used up its attempts: nothing retries it, so there is
    /// nothing to wait for.
    MigrationFailed,
    Resources,
    Database,
    Workloads,
    Route,
}

impl Obstacle {
    fn is_final(self) -> bool {
        self == Self::MigrationFailed
    }

    fn message(self, spec: &IdentityInstanceSpec) -> String {
        let minutes = deadline(spec).num_minutes();
        match self {
            Self::MigrationFailed => {
                format!("the database migrations of version {} failed", spec.version)
            }
            Self::Resources => {
                format!("its resources could not be created within {minutes} minutes")
            }
            Self::Database => format!("its database was not ready within {minutes} minutes"),
            Self::Workloads => format!("the instance was not ready within {minutes} minutes"),
            Self::Route => format!("its address was not served within {minutes} minutes"),
        }
    }
}

pub fn deadline(spec: &IdentityInstanceSpec) -> Duration {
    if spec.restore.is_some() || spec.dump_restore.is_some() {
        RESTORE_DEADLINE
    } else {
        DEADLINE
    }
}

fn started_condition(status: &IdentityInstanceStatus) -> Option<&Condition> {
    status
        .conditions
        .iter()
        .find(|condition| condition.condition_type == CONDITION_STARTED)
}

/// Whether the instance has yet to serve for the first time. An instance that
/// already had a phase when the operator learned to track this is left alone:
/// nothing says whether it ever ran.
pub fn is_pending(status: &IdentityInstanceStatus) -> bool {
    started_condition(status).is_some() || matches!(status.phase, None | Some(Phase::Pending))
}

/// Carries the clock of the first start from `previous` to `desired`, and
/// turns `desired` into `Failed` once `obstacle` has lasted for too long.
pub fn track(
    spec: &IdentityInstanceSpec,
    previous: &IdentityInstanceStatus,
    desired: &mut IdentityInstanceStatus,
    obstacle: Option<Obstacle>,
    now: DateTime<Utc>,
) {
    if spec.stopped || !is_pending(previous) {
        return;
    }
    let clock = started_condition(previous)
        .filter(|_| previous.phase != Some(Phase::Stopped))
        .map(|condition| condition.last_transition_time.clone());
    desired
        .conditions
        .retain(|condition| condition.condition_type != CONDITION_STARTED);
    let Some(obstacle) = obstacle else {
        return;
    };

    let since = clock.unwrap_or_else(|| now.to_rfc3339());
    let waited = DateTime::parse_from_rfc3339(&since)
        .map(|since| now - since.with_timezone(&Utc))
        .unwrap_or(Duration::zero());
    let given_up = obstacle.is_final() || waited >= deadline(spec);
    let message = given_up.then(|| obstacle.message(spec));
    if given_up {
        desired.phase = Some(Phase::Failed);
        desired.error = message.clone();
    }
    desired.conditions.push(Condition {
        condition_type: CONDITION_STARTED.to_string(),
        status: ConditionStatus::False,
        last_transition_time: since,
        reason: Some(
            if given_up {
                REASON_NEVER_STARTED
            } else {
                REASON_STARTING
            }
            .to_string(),
        ),
        message,
    });
}
