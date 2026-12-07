use std::{fmt, future::Future};

use crate::{
    CoreError,
    billing::{BillingError, ProviderCustomerId, ProviderPriceId, account::provider_reference},
    deployments::DeploymentId,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProviderSubscriptionId(String);

impl ProviderSubscriptionId {
    pub fn parse(raw: &str) -> Result<Self, BillingError> {
        provider_reference(raw).map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProviderSubscriptionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProviderSubscriptionItemId(String);

impl ProviderSubscriptionItemId {
    pub fn parse(raw: &str) -> Result<Self, BillingError> {
        provider_reference(raw).map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProviderSubscriptionItemId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemRef {
    pub subscription: ProviderSubscriptionId,
    pub item: ProviderSubscriptionItemId,
}

pub trait PaymentSubscriptions: Send + Sync {
    fn add_deployment(
        &self,
        customer: &ProviderCustomerId,
        existing: Option<&ProviderSubscriptionId>,
        deployment: DeploymentId,
        price: &ProviderPriceId,
    ) -> impl Future<Output = Result<ItemRef, CoreError>> + Send;

    fn change_price(
        &self,
        item: &ItemRef,
        price: &ProviderPriceId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn remove_deployment(
        &self,
        item: &ItemRef,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}

impl<T: PaymentSubscriptions> PaymentSubscriptions for &T {
    fn add_deployment(
        &self,
        customer: &ProviderCustomerId,
        existing: Option<&ProviderSubscriptionId>,
        deployment: DeploymentId,
        price: &ProviderPriceId,
    ) -> impl Future<Output = Result<ItemRef, CoreError>> + Send {
        (**self).add_deployment(customer, existing, deployment, price)
    }

    fn change_price(
        &self,
        item: &ItemRef,
        price: &ProviderPriceId,
    ) -> impl Future<Output = Result<(), CoreError>> + Send {
        (**self).change_price(item, price)
    }

    fn remove_deployment(
        &self,
        item: &ItemRef,
    ) -> impl Future<Output = Result<(), CoreError>> + Send {
        (**self).remove_deployment(item)
    }
}

/// The port of an installation without a payment provider. A lifecycle holds
/// none of it, so these methods are never reached.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoSubscriptions;

impl PaymentSubscriptions for NoSubscriptions {
    async fn add_deployment(
        &self,
        _customer: &ProviderCustomerId,
        _existing: Option<&ProviderSubscriptionId>,
        _deployment: DeploymentId,
        _price: &ProviderPriceId,
    ) -> Result<ItemRef, CoreError> {
        Err(BillingError::NotConfigured.into())
    }

    async fn change_price(
        &self,
        _item: &ItemRef,
        _price: &ProviderPriceId,
    ) -> Result<(), CoreError> {
        Err(BillingError::NotConfigured.into())
    }

    async fn remove_deployment(&self, _item: &ItemRef) -> Result<(), CoreError> {
        Err(BillingError::NotConfigured.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// @provider-billing-A1
    #[test]
    fn the_subscription_and_item_ids_follow_the_provider_reference_rule() {
        assert_eq!(
            ProviderSubscriptionId::parse(" sub_1 ").unwrap().as_str(),
            "sub_1"
        );
        assert_eq!(
            ProviderSubscriptionItemId::parse("si_1")
                .unwrap()
                .to_string(),
            "si_1"
        );
        assert!(ProviderSubscriptionId::parse("").is_err());
        assert!(ProviderSubscriptionId::parse("sub 1").is_err());
        assert!(ProviderSubscriptionItemId::parse("").is_err());
        assert!(ProviderSubscriptionItemId::parse("si 1").is_err());
    }
}
