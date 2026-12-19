use std::future::Future;

use autharie_auth::Identity;
use chrono::{DateTime, Utc};

use crate::{
    CoreError,
    activity::{Activity, ActivityWindow, BucketValue, MetricKey},
};

#[cfg_attr(test, mockall::automock)]
pub trait ActivityRepository: Send + Sync {
    fn snapshot(&self) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn series(
        &self,
        key: MetricKey,
        window: ActivityWindow,
    ) -> impl Future<Output = Result<Vec<BucketValue>, CoreError>> + Send;

    fn total(
        &self,
        key: MetricKey,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> impl Future<Output = Result<i64, CoreError>> + Send;

    fn provisioning_series(
        &self,
        window: ActivityWindow,
    ) -> impl Future<Output = Result<Vec<BucketValue>, CoreError>> + Send;

    fn provisioning_median(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> impl Future<Output = Result<Option<i64>, CoreError>> + Send;
}

pub trait ActivityService: Send + Sync {
    fn platform_activity(
        &self,
        identity: Identity,
        window: ActivityWindow,
    ) -> impl Future<Output = Result<Activity, CoreError>> + Send;
}
