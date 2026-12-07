use std::{fmt, future::Future, str::FromStr};

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{
    CoreError,
    billing::{BillingError, Money, TierCode},
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProviderProductId(String);

impl ProviderProductId {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProviderProductId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProviderPriceId(String);

impl ProviderPriceId {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProviderPriceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogueRefs {
    pub product: ProviderProductId,
    pub price: ProviderPriceId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BillingUnit {
    PerDeploymentMonth,
}

impl fmt::Display for BillingUnit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PerDeploymentMonth => f.write_str("per_deployment_month"),
        }
    }
}

impl FromStr for BillingUnit {
    type Err = BillingError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "per_deployment_month" => Ok(Self::PerDeploymentMonth),
            _ => Err(BillingError::InvalidBillingUnit {
                value: s.to_string(),
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogueOffer {
    pub code: TierCode,
    pub name: String,
    pub description: Option<String>,
    pub price: Money,
    pub unit: BillingUnit,
}

pub trait PaymentCatalogue: Send + Sync {
    /// Idempotent on `offer.code`: a retry returns the objects the first call made.
    fn create_offer(
        &self,
        offer: &CatalogueOffer,
    ) -> impl Future<Output = Result<CatalogueRefs, CoreError>> + Send;

    fn update_details(
        &self,
        refs: &CatalogueRefs,
        name: &str,
        description: Option<&str>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    /// Archives `refs.price` and returns the id of the new one.
    fn replace_price(
        &self,
        refs: &CatalogueRefs,
        offer: &CatalogueOffer,
    ) -> impl Future<Output = Result<ProviderPriceId, CoreError>> + Send;

    fn archive_offer(
        &self,
        refs: &CatalogueRefs,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}

impl<T: PaymentCatalogue> PaymentCatalogue for &T {
    fn create_offer(
        &self,
        offer: &CatalogueOffer,
    ) -> impl Future<Output = Result<CatalogueRefs, CoreError>> + Send {
        (**self).create_offer(offer)
    }

    fn update_details(
        &self,
        refs: &CatalogueRefs,
        name: &str,
        description: Option<&str>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send {
        (**self).update_details(refs, name, description)
    }

    fn replace_price(
        &self,
        refs: &CatalogueRefs,
        offer: &CatalogueOffer,
    ) -> impl Future<Output = Result<ProviderPriceId, CoreError>> + Send {
        (**self).replace_price(refs, offer)
    }

    fn archive_offer(
        &self,
        refs: &CatalogueRefs,
    ) -> impl Future<Output = Result<(), CoreError>> + Send {
        (**self).archive_offer(refs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unit_round_trips_through_its_text() {
        assert_eq!(
            BillingUnit::PerDeploymentMonth.to_string(),
            "per_deployment_month"
        );
        assert_eq!(
            "per_deployment_month".parse::<BillingUnit>(),
            Ok(BillingUnit::PerDeploymentMonth)
        );
        assert_eq!(
            "per_seat".parse::<BillingUnit>(),
            Err(BillingError::InvalidBillingUnit {
                value: "per_seat".to_string()
            })
        );
    }

    #[test]
    fn provider_ids_keep_their_text() {
        assert_eq!(ProviderProductId::new("prod_1").to_string(), "prod_1");
        assert_eq!(ProviderPriceId::new("price_1").as_str(), "price_1");
    }
}
