use std::collections::BTreeSet;
use std::str::FromStr;

use autharie_domain::{
    CoreError,
    billing::{
        BillingUnit, CatalogueRefs, Hosting, Money, OfferVisibility, ProviderPriceId,
        ProviderProductId, Tier, TierCode, TierLimits, ports::TierRepository,
    },
    deployments::DeploymentKind,
    offers::Offer,
    organisation::features::IamFeature,
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

use super::columns::{failed, invalid, parsed};

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = Tier, backend = Postgres)]
pub struct PostgresTierRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresTierRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

struct TierRow {
    code: String,
    name: String,
    monthly_price_minor: i64,
    entered_price_minor: Option<i64>,
    vat_rate_bp: i32,
    offer: String,
    features: Vec<String>,
    engines: Vec<String>,
    hostings: Vec<String>,
    availability: String,
    description: Option<String>,
    unit: String,
    limits: serde_json::Value,
    legacy: bool,
    provider_product_id: Option<String>,
    provider_price_id: Option<String>,
}

impl TryFrom<TierRow> for Tier {
    type Error = CoreError;

    fn try_from(row: TierRow) -> Result<Self, Self::Error> {
        let features = row
            .features
            .iter()
            .map(|feature| parsed::<IamFeature>("billing_tiers.features", feature))
            .collect::<Result<BTreeSet<_>, _>>()?;

        let engines = row
            .engines
            .iter()
            .map(|engine| {
                DeploymentKind::from_str(engine.as_str())
                    .map_err(|reason| invalid("billing_tiers.engines", engine, reason))
            })
            .collect::<Result<Vec<_>, _>>()?;

        let hostings = row
            .hostings
            .iter()
            .map(|hosting| parsed::<Hosting>("billing_tiers.hostings", hosting))
            .collect::<Result<Vec<_>, _>>()?;

        let limits = serde_json::from_value::<TierLimits>(row.limits)
            .map_err(|reason| invalid("billing_tiers.limits", "<json>", reason))?;

        let catalogue = match (row.provider_product_id, row.provider_price_id) {
            (Some(product), Some(price)) => Some(CatalogueRefs {
                product: ProviderProductId::new(product),
                price: ProviderPriceId::new(price),
            }),
            _ => None,
        };

        Ok(Tier {
            code: parsed::<TierCode>("billing_tiers.code", &row.code)?,
            name: row.name,
            monthly_price: Money::from_minor(row.monthly_price_minor),
            entered_price: Money::from_minor(
                row.entered_price_minor.unwrap_or(row.monthly_price_minor),
            ),
            vat_rate_bp: u32::try_from(row.vat_rate_bp)
                .map_err(|reason| invalid("billing_tiers.vat_rate_bp", "<int>", reason))?,
            offer: parsed::<Offer>("billing_tiers.offer", &row.offer)?,
            features,
            engines,
            hostings,
            availability: parsed::<OfferVisibility>(
                "billing_tiers.availability",
                &row.availability,
            )?,
            description: row.description,
            unit: parsed::<BillingUnit>("billing_tiers.unit", &row.unit)?,
            limits,
            legacy: row.legacy,
            catalogue,
        })
    }
}

#[traced_queries]
impl TierRepository for PostgresTierRepository<'_> {
    async fn list(&self) -> Result<Vec<Tier>, CoreError> {
        let rows = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                TierRow,
                r#"
                SELECT code, name, monthly_price_minor, entered_price_minor,
                       vat_rate_bp, offer, features, engines, hostings,
                       availability, description, unit, limits, legacy, provider_product_id,
                       provider_price_id
                FROM billing_tiers
                ORDER BY monthly_price_minor, code
                "#
            )
            .fetch_all(&mut ***tx)
            .await
        }
        .map_err(failed("list the tiers"))?;

        rows.into_iter().map(Tier::try_from).collect()
    }

    async fn find(&self, code: &TierCode) -> Result<Option<Tier>, CoreError> {
        let row = {
            let mut tx = self.tx.lock().await;
            sqlx::query_as!(
                TierRow,
                r#"
                SELECT code, name, monthly_price_minor, entered_price_minor,
                       vat_rate_bp, offer, features, engines, hostings,
                       availability, description, unit, limits, legacy, provider_product_id,
                       provider_price_id
                FROM billing_tiers
                WHERE code = $1
                "#,
                code.as_str()
            )
            .fetch_optional(&mut ***tx)
            .await
        }
        .map_err(failed("find the tier"))?;

        row.map(Tier::try_from).transpose()
    }

    async fn insert(&self, tier: &Tier) -> Result<(), CoreError> {
        let columns = Columns::of(tier)?;
        let mut tx = self.tx.lock().await;

        sqlx::query!(
            r#"
            INSERT INTO billing_tiers
                (code, name, monthly_price_minor, entered_price_minor,
                 vat_rate_bp, offer, features, engines, hostings,
                 availability, description, unit, limits, legacy, provider_product_id,
                 provider_price_id)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
            "#,
            tier.code.as_str(),
            tier.name,
            tier.monthly_price.minor(),
            tier.entered_price.minor(),
            i32::try_from(tier.vat_rate_bp).unwrap_or(i32::MAX),
            tier.offer.to_string(),
            &columns.features,
            &columns.engines,
            &columns.hostings,
            tier.availability.to_string(),
            tier.description,
            tier.unit.to_string(),
            columns.limits,
            tier.legacy,
            tier.catalogue.as_ref().map(|refs| refs.product.as_str()),
            tier.catalogue.as_ref().map(|refs| refs.price.as_str()),
        )
        .execute(&mut ***tx)
        .await
        .map_err(failed("insert the tier"))?;

        Ok(())
    }

    async fn update(&self, tier: &Tier) -> Result<(), CoreError> {
        let columns = Columns::of(tier)?;
        let mut tx = self.tx.lock().await;

        sqlx::query!(
            r#"
            UPDATE billing_tiers
            SET name = $2, monthly_price_minor = $3, entered_price_minor = $4,
                vat_rate_bp = $5, availability = $6, description = $7,
                limits = $8, provider_product_id = $9, provider_price_id = $10,
                updated_at = now()
            WHERE code = $1
            "#,
            tier.code.as_str(),
            tier.name,
            tier.monthly_price.minor(),
            tier.entered_price.minor(),
            i32::try_from(tier.vat_rate_bp).unwrap_or(i32::MAX),
            tier.availability.to_string(),
            tier.description,
            columns.limits,
            tier.catalogue.as_ref().map(|refs| refs.product.as_str()),
            tier.catalogue.as_ref().map(|refs| refs.price.as_str()),
        )
        .execute(&mut ***tx)
        .await
        .map_err(failed("update the tier"))?;

        Ok(())
    }

    async fn delete(&self, code: &TierCode) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;

        sqlx::query!("DELETE FROM billing_tiers WHERE code = $1", code.as_str())
            .execute(&mut ***tx)
            .await
            .map_err(failed("delete the tier"))?;

        Ok(())
    }

    async fn count_open_subscriptions(&self, code: &TierCode) -> Result<usize, CoreError> {
        let count = {
            let mut tx = self.tx.lock().await;
            sqlx::query_scalar!(
                r#"
                SELECT count(*) AS "count!"
                FROM billing_subscriptions
                WHERE tier_code = $1 AND ends_at IS NULL
                "#,
                code.as_str()
            )
            .fetch_one(&mut ***tx)
            .await
        }
        .map_err(failed("count the open subscriptions of the tier"))?;

        Ok(usize::try_from(count).unwrap_or(usize::MAX))
    }

    async fn count_past_subscriptions(&self, code: &TierCode) -> Result<usize, CoreError> {
        let count = {
            let mut tx = self.tx.lock().await;
            sqlx::query_scalar!(
                r#"
                SELECT count(*) AS "count!"
                FROM billing_subscriptions
                WHERE tier_code = $1 AND ends_at IS NOT NULL
                "#,
                code.as_str()
            )
            .fetch_one(&mut ***tx)
            .await
        }
        .map_err(failed("count the past subscriptions of the tier"))?;

        Ok(usize::try_from(count).unwrap_or(usize::MAX))
    }
}

struct Columns {
    features: Vec<String>,
    engines: Vec<String>,
    hostings: Vec<String>,
    limits: serde_json::Value,
}

impl Columns {
    fn of(tier: &Tier) -> Result<Self, CoreError> {
        Ok(Self {
            features: tier.features.iter().map(ToString::to_string).collect(),
            engines: tier.engines.iter().map(ToString::to_string).collect(),
            hostings: tier.hostings.iter().map(ToString::to_string).collect(),
            limits: serde_json::to_value(tier.limits).map_err(failed_json)?,
        })
    }
}

fn failed_json(error: serde_json::Error) -> CoreError {
    CoreError::DatabaseError {
        message: format!("Failed to write the limits of the tier: {error}"),
    }
}
