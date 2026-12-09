use std::future::Future;

use autharie_auth::Identity;
use chrono::{DateTime, Utc};

use crate::{
    CoreError,
    revenue::{FailedPayment, Figures, OfferRevenue, Revenue, RevenueWindow, SubscriptionRow},
};

#[cfg_attr(test, mockall::automock)]
pub trait RevenueRepository: Send + Sync {
    fn snapshot(&self) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn figures_at(
        &self,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<Figures, CoreError>> + Send;

    fn offers_at(
        &self,
        at: DateTime<Utc>,
    ) -> impl Future<Output = Result<Vec<OfferRevenue>, CoreError>> + Send;

    fn figures_over(
        &self,
        instants: &[DateTime<Utc>],
    ) -> impl Future<Output = Result<Vec<Figures>, CoreError>> + Send;

    fn subscriptions_around(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> impl Future<Output = Result<Vec<SubscriptionRow>, CoreError>> + Send;

    fn failed_payments(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<FailedPayment>, CoreError>> + Send;
}

pub trait RevenueService: Send + Sync {
    fn platform_revenue(
        &self,
        identity: Identity,
        window: RevenueWindow,
    ) -> impl Future<Output = Result<Revenue, CoreError>> + Send;
}
