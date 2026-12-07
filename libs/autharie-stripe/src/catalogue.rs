use autharie_domain::{
    CoreError,
    billing::{
        BillingError, BillingUnit, CatalogueOffer, CatalogueRefs, PaymentCatalogue,
        ProviderPriceId, ProviderProductId,
    },
};
use reqwest::Method;

use crate::{
    CURRENCY, PRICE, PRICES, PRODUCT, PRODUCTS, StripePaymentProvider,
    client::{Client, malformed},
    form::Form,
    wire::Created,
};

fn unit_label(unit: BillingUnit) -> &'static str {
    match unit {
        BillingUnit::PerDeploymentHour => "hour",
        BillingUnit::PerDeploymentDay => "day",
        BillingUnit::PerDeploymentWeek => "week",
        BillingUnit::PerDeploymentMonth => "month",
    }
}

async fn new_price(
    client: &Client,
    product: &ProviderProductId,
    offer: &CatalogueOffer,
    replacing: Option<&ProviderPriceId>,
) -> Result<ProviderPriceId, BillingError> {
    let key = match replacing {
        Some(old) => format!(
            "offer:{}:price:{}:{}:{}:{}:{}",
            offer.code,
            old.as_str(),
            offer.price.minor(),
            offer.price_excluding_tax.minor(),
            offer.vat_rate_bp,
            offer.unit
        ),
        None => format!(
            "offer:{}:price:{}:{}:{}:{}",
            offer.code,
            offer.price.minor(),
            offer.price_excluding_tax.minor(),
            offer.vat_rate_bp,
            offer.unit
        ),
    };
    let amount = offer.price.minor().to_string();
    let excluding_tax = offer.price_excluding_tax.minor().to_string();
    let vat_rate = offer.vat_rate_bp.to_string();
    let form = Form::new()
        .field("product", product.as_str())
        .field("currency", CURRENCY)
        .field("unit_amount", &amount)
        .field("tax_behavior", "inclusive")
        .field("metadata[offer_code]", offer.code.as_str())
        .field("metadata[unit]", offer.unit.as_str())
        .field("metadata[price_excluding_tax]", &excluding_tax)
        .field("metadata[vat_rate_bp]", &vat_rate)
        .field("recurring[interval]", "month");

    let created: Created = client.post(PRICES, &[], &form, &key).await?;

    Ok(ProviderPriceId::new(created.id))
}

async fn deactivate_price(client: &Client, price: &ProviderPriceId) -> Result<(), BillingError> {
    let form = Form::new().field("active", "false");

    client
        .post::<Created>(
            PRICE,
            &[price.as_str()],
            &form,
            &format!("price:{}:archive", price.as_str()),
        )
        .await
        .map(drop)
}

async fn deactivate_product(
    client: &Client,
    product: &ProviderProductId,
) -> Result<(), BillingError> {
    let form = Form::new().field("active", "false");

    client
        .post::<Created>(
            PRODUCT,
            &[product.as_str()],
            &form,
            &format!("product:{}:archive", product.as_str()),
        )
        .await
        .map(drop)
}

impl PaymentCatalogue for StripePaymentProvider {
    async fn create_offer(&self, offer: &CatalogueOffer) -> Result<CatalogueRefs, CoreError> {
        let form = Form::new()
            .field("name", &offer.name)
            .optional("description", offer.description.as_deref())
            .field("unit_label", unit_label(offer.unit))
            .field("metadata[offer_code]", offer.code.as_str())
            .field("metadata[unit]", offer.unit.as_str());

        let created: Created = self
            .client
            .post(
                PRODUCTS,
                &[],
                &form,
                &format!("offer:{}:product", offer.code),
            )
            .await?;

        if created.id.is_empty() {
            return Err(malformed(&Method::POST, PRODUCTS).into());
        }

        let product = ProviderProductId::new(created.id);
        let price = new_price(&self.client, &product, offer, None).await?;

        Ok(CatalogueRefs { product, price })
    }

    async fn update_details(
        &self,
        refs: &CatalogueRefs,
        name: &str,
        description: Option<&str>,
    ) -> Result<(), CoreError> {
        let form = Form::new()
            .field("name", name)
            .field("description", description.unwrap_or_default());

        self.client
            .post::<Created>(
                PRODUCT,
                &[refs.product.as_str()],
                &form,
                &format!(
                    "product:{}:update:{}",
                    refs.product.as_str(),
                    uuid::Uuid::new_v4()
                ),
            )
            .await?;

        Ok(())
    }

    async fn replace_price(
        &self,
        refs: &CatalogueRefs,
        offer: &CatalogueOffer,
    ) -> Result<ProviderPriceId, CoreError> {
        let price = new_price(&self.client, &refs.product, offer, Some(&refs.price)).await?;

        if price != refs.price {
            deactivate_price(&self.client, &refs.price).await?;
        }

        Ok(price)
    }

    async fn archive_offer(&self, refs: &CatalogueRefs) -> Result<(), CoreError> {
        deactivate_price(&self.client, &refs.price).await?;
        deactivate_product(&self.client, &refs.product).await?;

        Ok(())
    }
}
