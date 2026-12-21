use std::collections::HashSet;

use autharie_domain::{
    dataplane::{
        cloud_provider::Provider,
        value_objects::{DataPlaneId, Region},
    },
    deployments::DeploymentId,
    signals::{Signal, SignalId, SignalKind, SignalSubject},
};
use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

/// How long a deleted deployment's cluster may keep resources at its provider
/// before staff hear about it. A teardown pass runs every few seconds and a
/// build claim lapses within minutes, so past this something is stuck.
pub const TEARDOWN_GRACE: Duration = Duration::minutes(10);

/// A deleted deployment whose data plane still holds unreleased resources at
/// its provider past [`TEARDOWN_GRACE`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverdueTeardown {
    pub deployment_id: DeploymentId,
    pub data_plane_id: DataPlaneId,
    pub provider: Provider,
    pub region: Region,
    pub deleted_at: DateTime<Utc>,
}

impl OverdueTeardown {
    pub fn dedup_key(data_plane_id: DataPlaneId) -> String {
        format!("teardown-overdue-{}", data_plane_id.0)
    }

    pub fn signal(&self, now: DateTime<Utc>) -> Signal {
        let minutes = (now - self.deleted_at).num_minutes();
        Signal::open(
            SignalId(Uuid::new_v4()),
            SignalKind::TeardownOverdue,
            SignalSubject::Dataplane {
                id: self.data_plane_id,
            },
            Self::dedup_key(self.data_plane_id),
            format!(
                "Deployment {} was deleted {minutes} minutes ago and its data plane {} still holds resources at {} in {}",
                self.deployment_id.0,
                self.data_plane_id.0,
                self.provider.as_str(),
                self.region.as_str(),
            ),
            now,
        )
    }
}

/// The open signals whose teardown is no longer overdue: their plane released
/// everything, so they are closed.
pub fn resolved<'a>(open: &'a [String], overdue: &[OverdueTeardown]) -> Vec<&'a str> {
    let still: HashSet<String> = overdue
        .iter()
        .map(|teardown| OverdueTeardown::dedup_key(teardown.data_plane_id))
        .collect();
    open.iter()
        .filter(|key| !still.contains(*key))
        .map(String::as_str)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overdue(deleted_minutes_ago: i64, now: DateTime<Utc>) -> OverdueTeardown {
        OverdueTeardown {
            deployment_id: DeploymentId(Uuid::new_v4()),
            data_plane_id: DataPlaneId(Uuid::new_v4()),
            provider: Provider::Ovh,
            region: Region::new("gra"),
            deleted_at: now - Duration::minutes(deleted_minutes_ago),
        }
    }

    #[test]
    fn the_signal_names_the_deployment_the_plane_the_provider_and_the_region() {
        let now = Utc::now();
        let teardown = overdue(25, now);

        let signal = teardown.signal(now);

        assert_eq!(signal.kind, SignalKind::TeardownOverdue);
        assert_eq!(
            signal.subject,
            SignalSubject::Dataplane {
                id: teardown.data_plane_id
            }
        );
        assert_eq!(
            signal.dedup_key,
            format!("teardown-overdue-{}", teardown.data_plane_id.0)
        );
        assert!(
            signal
                .message
                .contains(&teardown.deployment_id.0.to_string())
        );
        assert!(
            signal
                .message
                .contains(&teardown.data_plane_id.0.to_string())
        );
        assert!(signal.message.contains("at ovh in gra"));
        assert!(signal.message.contains("25 minutes ago"));
    }

    #[test]
    fn a_signal_whose_plane_is_no_longer_overdue_is_resolved() {
        let now = Utc::now();
        let still = overdue(30, now);
        let open = vec![
            OverdueTeardown::dedup_key(still.data_plane_id),
            OverdueTeardown::dedup_key(DataPlaneId(Uuid::new_v4())),
        ];

        let resolved = resolved(&open, std::slice::from_ref(&still));

        assert_eq!(resolved, vec![open[1].as_str()]);
    }

    #[test]
    fn teardowns_get_ten_minutes_before_staff_hear_about_them() {
        assert_eq!(TEARDOWN_GRACE, Duration::minutes(10));
    }
}
