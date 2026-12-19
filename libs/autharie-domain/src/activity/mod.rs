pub mod ports;
pub mod service;

use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use thiserror::Error;
use utoipa::ToSchema;

pub const MAX_RANGE_DAYS: i64 = 366;
pub const MAX_BUCKETS: i64 = 400;
pub const ALLOWED_BUCKET_SECONDS: [i64; 3] = [3600, 14400, 86400];

const NANOS_PER_SECOND: i64 = 1_000_000_000;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ActivityError {
    #[error("{field}: {reason}")]
    Invalid { field: &'static str, reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MetricKey {
    SignIns,
    ActiveUsers,
    Requests,
    DeploymentsCreated,
    SupportTickets,
    FailedProvisions,
    StaffActions,
}

impl MetricKey {
    pub const ALL: [Self; 7] = [
        Self::SignIns,
        Self::ActiveUsers,
        Self::Requests,
        Self::DeploymentsCreated,
        Self::SupportTickets,
        Self::FailedProvisions,
        Self::StaffActions,
    ];

    pub fn is_additive(self) -> bool {
        self != Self::ActiveUsers
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivityWindow {
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    bucket_seconds: i64,
}

fn invalid(field: &'static str, reason: impl Into<String>) -> ActivityError {
    ActivityError::Invalid {
        field,
        reason: reason.into(),
    }
}

impl ActivityWindow {
    pub fn try_new(
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        bucket_seconds: i64,
    ) -> Result<Self, ActivityError> {
        if from >= to {
            return Err(invalid("from", "must be before to"));
        }
        if to - from > Duration::days(MAX_RANGE_DAYS) {
            return Err(invalid(
                "to",
                format!("the range must not exceed {MAX_RANGE_DAYS} days"),
            ));
        }
        if !ALLOWED_BUCKET_SECONDS.contains(&bucket_seconds) {
            return Err(invalid("bucket", "must be 3600, 14400 or 86400"));
        }
        let window = Self {
            from,
            to,
            bucket_seconds,
        };
        if window.bucket_count() > MAX_BUCKETS as usize {
            return Err(invalid(
                "bucket",
                format!("the range must not span more than {MAX_BUCKETS} buckets"),
            ));
        }
        Ok(window)
    }

    pub fn from(&self) -> DateTime<Utc> {
        self.from
    }

    pub fn to(&self) -> DateTime<Utc> {
        self.to
    }

    pub fn bucket_seconds(&self) -> i64 {
        self.bucket_seconds
    }

    pub fn bucket_count(&self) -> usize {
        let range_nanos = (self.to - self.from).num_nanoseconds().unwrap_or(i64::MAX);
        let bucket_nanos = self.bucket_seconds * NANOS_PER_SECOND;
        let buckets = (range_nanos + bucket_nanos - 1) / bucket_nanos;
        usize::try_from(buckets).unwrap_or(usize::MAX)
    }

    pub fn bucket_start(&self, index: usize) -> DateTime<Utc> {
        let offset = self.bucket_seconds * i64::try_from(index).unwrap_or(i64::MAX);
        self.from + Duration::seconds(offset)
    }

    pub fn bucket_end(&self, index: usize) -> DateTime<Utc> {
        self.bucket_start(index + 1).min(self.to)
    }

    pub fn previous(&self) -> (DateTime<Utc>, DateTime<Utc>) {
        (self.from - (self.to - self.from), self.from)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BucketValue {
    pub index: i64,
    pub value: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct ActivityPoint {
    pub at: DateTime<Utc>,
    pub value: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ActivityMetric {
    pub key: MetricKey,
    pub total: i64,
    pub previous_total: i64,
    pub points: Vec<ActivityPoint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProvisioningPoint {
    pub at: DateTime<Utc>,
    pub median_seconds: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Provisioning {
    pub median_seconds: Option<i64>,
    pub points: Vec<ProvisioningPoint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Activity {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub bucket_seconds: i64,
    pub metrics: Vec<ActivityMetric>,
    pub provisioning: Provisioning,
}

fn slot_of(window: &ActivityWindow, index: i64) -> Option<usize> {
    usize::try_from(index)
        .ok()
        .filter(|slot| *slot < window.bucket_count())
}

pub fn fill_points(window: &ActivityWindow, values: &[BucketValue]) -> Vec<ActivityPoint> {
    let mut points: Vec<ActivityPoint> = (0..window.bucket_count())
        .map(|slot| ActivityPoint {
            at: window.bucket_start(slot),
            value: 0,
        })
        .collect();
    for value in values {
        if let Some(slot) = slot_of(window, value.index) {
            points[slot].value += value.value;
        }
    }
    points
}

pub fn fill_provisioning(
    window: &ActivityWindow,
    values: &[BucketValue],
) -> Vec<ProvisioningPoint> {
    let mut points: Vec<ProvisioningPoint> = (0..window.bucket_count())
        .map(|slot| ProvisioningPoint {
            at: window.bucket_start(slot),
            median_seconds: None,
        })
        .collect();
    for value in values {
        if let Some(slot) = slot_of(window, value.index) {
            points[slot].median_seconds = Some(value.value);
        }
    }
    points
}

impl ActivityMetric {
    pub fn from_series(
        key: MetricKey,
        window: &ActivityWindow,
        values: &[BucketValue],
        total: Option<i64>,
        previous_total: i64,
    ) -> Self {
        let points = fill_points(window, values);
        let total = total.unwrap_or_else(|| points.iter().map(|point| point.value).sum());
        Self {
            key,
            total,
            previous_total,
            points,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .expect("a valid instant")
            .with_timezone(&Utc)
    }

    fn window(from: &str, to: &str, bucket: i64) -> Result<ActivityWindow, ActivityError> {
        ActivityWindow::try_new(at(from), at(to), bucket)
    }

    #[test]
    fn spec_platform_activity_1_from_must_be_before_to() {
        assert!(window("2026-12-01T00:00:00Z", "2026-12-01T00:00:00Z", 3600).is_err());
        assert!(window("2026-12-02T00:00:00Z", "2026-12-01T00:00:00Z", 3600).is_err());
        assert!(window("2026-12-01T00:00:00Z", "2026-12-01T00:00:01Z", 3600).is_ok());
    }

    #[test]
    fn spec_platform_activity_2_the_range_is_at_most_366_days() {
        assert!(window("2026-01-01T00:00:00Z", "2027-01-02T00:00:00Z", 86400).is_ok());
        assert!(window("2026-01-01T00:00:00Z", "2027-01-02T00:00:01Z", 86400).is_err());
    }

    #[test]
    fn spec_platform_activity_3_the_bucket_is_an_hour_four_hours_or_a_day() {
        for bucket in [0, 60, 7200, 3601, -3600, 604_800] {
            assert!(
                window("2026-12-01T00:00:00Z", "2026-12-02T00:00:00Z", bucket).is_err(),
                "{bucket}"
            );
        }
        for bucket in [3600, 14400, 86400] {
            assert!(
                window("2026-12-01T00:00:00Z", "2026-12-02T00:00:00Z", bucket).is_ok(),
                "{bucket}"
            );
        }
    }

    #[test]
    fn spec_platform_activity_4_at_most_400_buckets() {
        assert!(window("2026-12-01T00:00:00Z", "2026-12-17T16:00:00Z", 3600).is_ok());
        assert!(window("2026-12-01T00:00:00Z", "2026-12-17T16:00:01Z", 3600).is_err());
        assert!(window("2026-01-01T00:00:00Z", "2026-03-08T16:00:00Z", 14400).is_ok());
        assert!(window("2026-01-01T00:00:00Z", "2026-03-08T16:00:01Z", 14400).is_err());
    }

    #[test]
    fn spec_platform_activity_5_the_last_bucket_is_clipped_at_to() {
        let window = window("2026-12-01T00:00:00Z", "2026-12-01T02:30:00Z", 3600).unwrap();

        assert_eq!(window.bucket_count(), 3);
        assert_eq!(window.bucket_start(0), at("2026-12-01T00:00:00Z"));
        assert_eq!(window.bucket_end(0), at("2026-12-01T01:00:00Z"));
        assert_eq!(window.bucket_start(2), at("2026-12-01T02:00:00Z"));
        assert_eq!(window.bucket_end(2), at("2026-12-01T02:30:00Z"));
    }

    #[test]
    fn spec_platform_activity_5_an_exact_multiple_has_no_extra_bucket() {
        let window = window("2026-12-01T00:00:00Z", "2026-12-02T00:00:00Z", 14400).unwrap();

        assert_eq!(window.bucket_count(), 6);
        assert_eq!(window.bucket_end(5), at("2026-12-02T00:00:00Z"));
    }

    #[test]
    fn spec_platform_activity_6_the_previous_period_ends_where_the_range_starts() {
        let window = window("2026-12-10T06:00:00Z", "2026-12-13T00:00:00Z", 86400).unwrap();

        let (from, to) = window.previous();

        assert_eq!(to, at("2026-12-10T06:00:00Z"));
        assert_eq!(from, at("2026-12-07T12:00:00Z"));
    }

    #[test]
    fn spec_platform_activity_7_empty_buckets_are_filled_with_zero() {
        let window = window("2026-12-01T00:00:00Z", "2026-12-01T04:00:00Z", 3600).unwrap();
        let values = [
            BucketValue { index: 1, value: 5 },
            BucketValue { index: 3, value: 2 },
        ];

        let points = fill_points(&window, &values);

        assert_eq!(
            points.iter().map(|point| point.value).collect::<Vec<_>>(),
            vec![0, 5, 0, 2]
        );
        assert_eq!(points[2].at, at("2026-12-01T02:00:00Z"));
    }

    #[test]
    fn spec_platform_activity_7_values_outside_the_buckets_are_ignored() {
        let window = window("2026-12-01T00:00:00Z", "2026-12-01T02:00:00Z", 3600).unwrap();
        let values = [
            BucketValue {
                index: -1,
                value: 9,
            },
            BucketValue { index: 2, value: 9 },
            BucketValue { index: 0, value: 1 },
        ];

        let points = fill_points(&window, &values);

        assert_eq!(
            points.iter().map(|point| point.value).collect::<Vec<_>>(),
            vec![1, 0]
        );
    }

    #[test]
    fn spec_platform_activity_7_a_bucket_without_deployments_has_no_median() {
        let window = window("2026-12-01T00:00:00Z", "2026-12-01T03:00:00Z", 3600).unwrap();

        let points = fill_provisioning(&window, &[BucketValue { index: 1, value: 0 }]);

        assert_eq!(
            points
                .iter()
                .map(|point| point.median_seconds)
                .collect::<Vec<_>>(),
            vec![None, Some(0), None]
        );
    }

    #[test]
    fn spec_platform_activity_8_an_additive_total_is_the_sum_of_the_points() {
        let window = window("2026-12-01T00:00:00Z", "2026-12-01T03:00:00Z", 3600).unwrap();
        let values = [
            BucketValue { index: 0, value: 4 },
            BucketValue { index: 2, value: 6 },
        ];

        let metric = ActivityMetric::from_series(MetricKey::Requests, &window, &values, None, 7);

        assert_eq!(metric.total, 10);
        assert_eq!(metric.previous_total, 7);
    }

    #[test]
    fn spec_platform_activity_8_a_given_total_is_kept() {
        let window = window("2026-12-01T00:00:00Z", "2026-12-01T03:00:00Z", 3600).unwrap();
        let values = [
            BucketValue { index: 0, value: 4 },
            BucketValue { index: 2, value: 6 },
        ];

        let metric =
            ActivityMetric::from_series(MetricKey::ActiveUsers, &window, &values, Some(6), 0);

        assert_eq!(metric.total, 6);
    }

    #[test]
    fn spec_platform_activity_9_the_metrics_come_in_a_fixed_order() {
        let keys: Vec<String> = MetricKey::ALL
            .iter()
            .map(|key| {
                serde_json::to_value(key)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();

        assert_eq!(
            keys,
            [
                "sign_ins",
                "active_users",
                "requests",
                "deployments_created",
                "support_tickets",
                "failed_provisions",
                "staff_actions"
            ]
        );
    }

    #[test]
    fn spec_platform_activity_9_only_active_users_is_not_additive() {
        let not_additive: Vec<_> = MetricKey::ALL
            .iter()
            .filter(|key| !key.is_additive())
            .collect();

        assert_eq!(not_additive, [&MetricKey::ActiveUsers]);
    }
}
