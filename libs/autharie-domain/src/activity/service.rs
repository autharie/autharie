use autharie_auth::Identity;

use crate::{
    CoreError,
    activity::{
        Activity, ActivityMetric, ActivityWindow, MetricKey, Provisioning, fill_provisioning,
        ports::ActivityRepository,
    },
    platform::{PlatformRight, ports::PlatformPolicy},
};

pub struct ActivityServiceImpl<R, P>
where
    R: ActivityRepository,
    P: PlatformPolicy,
{
    activity: R,
    platform: P,
}

impl<R, P> ActivityServiceImpl<R, P>
where
    R: ActivityRepository,
    P: PlatformPolicy,
{
    pub fn new(activity: R, platform: P) -> Self {
        Self { activity, platform }
    }

    pub async fn report(
        &self,
        identity: Identity,
        window: ActivityWindow,
    ) -> Result<Activity, CoreError> {
        self.platform
            .require(identity, PlatformRight::ViewEstate)
            .await?;
        self.activity.snapshot().await?;

        let (previous_from, previous_to) = window.previous();

        let mut metrics = Vec::with_capacity(MetricKey::ALL.len());
        for key in MetricKey::ALL {
            let values = self.activity.series(key, window).await?;
            let total = if key.is_additive() {
                None
            } else {
                Some(self.activity.total(key, window.from(), window.to()).await?)
            };
            let previous_total = self.activity.total(key, previous_from, previous_to).await?;
            metrics.push(ActivityMetric::from_series(
                key,
                &window,
                &values,
                total,
                previous_total,
            ));
        }

        let values = self.activity.provisioning_series(window).await?;
        let median_seconds = self
            .activity
            .provisioning_median(window.from(), window.to())
            .await?;

        Ok(Activity {
            from: window.from(),
            to: window.to(),
            bucket_seconds: window.bucket_seconds(),
            metrics,
            provisioning: Provisioning {
                median_seconds,
                points: fill_provisioning(&window, &values),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use autharie_auth::User;
    use chrono::{DateTime, Utc};

    use super::*;
    use crate::{
        activity::{BucketValue, ports::MockActivityRepository},
        platform::PlatformRights,
    };

    struct Rights {
        staff: bool,
    }

    impl PlatformPolicy for Rights {
        async fn require(&self, _: Identity, right: PlatformRight) -> Result<(), CoreError> {
            if self.staff && right == PlatformRight::ViewEstate {
                Ok(())
            } else {
                Err(CoreError::MissingPlatformRight {
                    right: right.to_string(),
                })
            }
        }

        async fn rights_of(&self, _: Identity) -> Result<PlatformRights, CoreError> {
            Ok(PlatformRights::default())
        }
    }

    fn identity() -> Identity {
        Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: "user".to_string(),
            username: "user".to_string(),
            email: None,
            name: None,
            roles: vec![],
        })
    }

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .expect("a valid instant")
            .with_timezone(&Utc)
    }

    fn window() -> ActivityWindow {
        ActivityWindow::try_new(at("2026-12-01T00:00:00Z"), at("2026-12-01T03:00:00Z"), 3600)
            .unwrap()
    }

    #[tokio::test]
    async fn spec_platform_activity_10_a_caller_without_view_estate_is_refused_and_reads_nothing() {
        let mut repository = MockActivityRepository::new();
        repository.expect_snapshot().never();
        repository.expect_series().never();
        repository.expect_total().never();

        let result = ActivityServiceImpl::new(repository, Rights { staff: false })
            .report(identity(), window())
            .await;

        assert!(matches!(
            result,
            Err(CoreError::MissingPlatformRight { .. })
        ));
    }

    #[tokio::test]
    async fn spec_platform_activity_11_the_report_has_every_metric_in_order_zero_filled() {
        let mut repository = MockActivityRepository::new();
        repository
            .expect_snapshot()
            .times(1)
            .returning(|| Box::pin(async { Ok(()) }));
        repository
            .expect_series()
            .returning(|_, _| Box::pin(async { Ok(vec![BucketValue { index: 1, value: 3 }]) }));
        repository
            .expect_total()
            .returning(|_, _, _| Box::pin(async { Ok(9) }));
        repository.expect_provisioning_series().returning(|_| {
            Box::pin(async {
                Ok(vec![BucketValue {
                    index: 0,
                    value: 40,
                }])
            })
        });
        repository
            .expect_provisioning_median()
            .returning(|_, _| Box::pin(async { Ok(Some(40)) }));

        let activity = ActivityServiceImpl::new(repository, Rights { staff: true })
            .report(identity(), window())
            .await
            .unwrap();

        let keys: Vec<_> = activity.metrics.iter().map(|metric| metric.key).collect();
        assert_eq!(keys, MetricKey::ALL);
        assert_eq!(activity.bucket_seconds, 3600);
        for metric in &activity.metrics {
            assert_eq!(metric.points.len(), 3);
            assert_eq!(metric.points[0].value, 0);
            assert_eq!(metric.points[1].value, 3);
            assert_eq!(metric.previous_total, 9);
        }
        assert_eq!(activity.metrics[0].total, 3);
        assert_eq!(activity.metrics[1].total, 9);
        assert_eq!(activity.provisioning.median_seconds, Some(40));
        assert_eq!(activity.provisioning.points[0].median_seconds, Some(40));
        assert_eq!(activity.provisioning.points[1].median_seconds, None);
    }
}
