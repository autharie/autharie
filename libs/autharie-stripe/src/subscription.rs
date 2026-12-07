use autharie_domain::{
    CoreError,
    billing::{
        BillingError, ItemRef, PaymentSubscriptions, ProviderCustomerId, ProviderPriceId,
        ProviderSubscriptionId, ProviderSubscriptionItemId,
    },
    deployments::DeploymentId,
};
use reqwest::Method;

use crate::{
    PRICE, StripePaymentProvider,
    client::{Client, malformed},
    form::Form,
    wire::{Created, NewSubscription, Price},
};

const SUBSCRIPTIONS: &str = "/v1/subscriptions";
const SUBSCRIPTION: &str = "/v1/subscriptions/{subscription}";
const SUBSCRIPTION_ITEMS: &str = "/v1/subscription_items";
const SUBSCRIPTION_ITEM: &str = "/v1/subscription_items/{item}";

const PRORATE: &str = "create_prorations";
const INVOICE_NOW: &str = "always_invoice";
const FAIL_UNPAID: &str = "error_if_incomplete";

fn refused() -> BillingError {
    BillingError::PaymentRefused {
        reason: "the card or the payment method was refused".to_string(),
    }
}

fn reference<T>(
    parsed: Result<T, BillingError>,
    template: &'static str,
) -> Result<T, BillingError> {
    parsed.map_err(|_| malformed(&Method::POST, template))
}

/// Stripe refuses two items on one subscription that use the same price, which
/// is exactly what two deployments on one offer are. Each item therefore gets
/// a price of its own, created inline from the catalogue price and attached to
/// the same product.
async fn terms(client: &Client, price: &ProviderPriceId) -> Result<Price, BillingError> {
    client.get(PRICE, &[price.as_str()], &[]).await
}

async fn start(
    client: &Client,
    customer: &ProviderCustomerId,
    deployment: DeploymentId,
    price: &ProviderPriceId,
) -> Result<ItemRef, BillingError> {
    let deployment = deployment.to_string();
    let terms = terms(client, price).await?;
    let amount = terms.unit_amount.to_string();
    let form = Form::new()
        .field("customer", customer.as_str())
        .field("collection_method", "charge_automatically")
        .field("items[0][price_data][product]", &terms.product)
        .field("items[0][price_data][currency]", &terms.currency)
        .field("items[0][price_data][unit_amount]", &amount)
        .field("items[0][price_data][recurring][interval]", "month")
        .field("items[0][metadata][deployment_id]", &deployment)
        .field("payment_behavior", FAIL_UNPAID)
        .field("proration_behavior", PRORATE);

    let created: NewSubscription = client
        .post(SUBSCRIPTIONS, &[], &form, &format!("sub:{deployment}:add"))
        .await?;

    if created.status.as_deref() == Some("incomplete") {
        return Err(refused());
    }

    let item = created
        .items
        .and_then(|items| items.data.into_iter().next())
        .ok_or_else(|| malformed(&Method::POST, SUBSCRIPTIONS))?;

    Ok(ItemRef {
        subscription: reference(ProviderSubscriptionId::parse(&created.id), SUBSCRIPTIONS)?,
        item: reference(ProviderSubscriptionItemId::parse(&item.id), SUBSCRIPTIONS)?,
    })
}

async fn join(
    client: &Client,
    subscription: &ProviderSubscriptionId,
    deployment: DeploymentId,
    price: &ProviderPriceId,
) -> Result<ItemRef, BillingError> {
    let deployment = deployment.to_string();
    let terms = terms(client, price).await?;
    let amount = terms.unit_amount.to_string();
    let form = Form::new()
        .field("subscription", subscription.as_str())
        .field("price_data[product]", &terms.product)
        .field("price_data[currency]", &terms.currency)
        .field("price_data[unit_amount]", &amount)
        .field("price_data[recurring][interval]", "month")
        .field("metadata[deployment_id]", &deployment)
        .field("payment_behavior", FAIL_UNPAID)
        .field("proration_behavior", INVOICE_NOW);

    let created: Created = client
        .post(
            SUBSCRIPTION_ITEMS,
            &[],
            &form,
            &format!("sub:{deployment}:add"),
        )
        .await?;

    Ok(ItemRef {
        subscription: subscription.clone(),
        item: reference(
            ProviderSubscriptionItemId::parse(&created.id),
            SUBSCRIPTION_ITEMS,
        )?,
    })
}

async fn cancel(client: &Client, item: &ItemRef) -> Result<(), BillingError> {
    let key = format!("sub:{}:cancel", item.subscription);

    match client
        .delete::<Created>(
            SUBSCRIPTION,
            &[item.subscription.as_str()],
            &[("prorate", "true")],
            &key,
        )
        .await
    {
        Ok(_) => Ok(()),
        Err(failed) if failed.is_gone() => Ok(()),
        Err(failed) => Err(failed.into()),
    }
}

impl PaymentSubscriptions for StripePaymentProvider {
    async fn add_deployment(
        &self,
        customer: &ProviderCustomerId,
        existing: Option<&ProviderSubscriptionId>,
        deployment: DeploymentId,
        price: &ProviderPriceId,
    ) -> Result<ItemRef, CoreError> {
        let item = match existing {
            Some(subscription) => join(&self.client, subscription, deployment, price).await?,
            None => start(&self.client, customer, deployment, price).await?,
        };

        Ok(item)
    }

    async fn change_price(&self, item: &ItemRef, price: &ProviderPriceId) -> Result<(), CoreError> {
        let terms = terms(&self.client, price).await?;
        let amount = terms.unit_amount.to_string();
        let form = Form::new()
            .field("price_data[product]", &terms.product)
            .field("price_data[currency]", &terms.currency)
            .field("price_data[unit_amount]", &amount)
            .field("price_data[recurring][interval]", "month")
            .field("proration_behavior", INVOICE_NOW);

        self.client
            .post::<Created>(
                SUBSCRIPTION_ITEM,
                &[item.item.as_str()],
                &form,
                &format!("sub:{}:price:{}", item.item, price.as_str()),
            )
            .await?;

        Ok(())
    }

    async fn remove_deployment(&self, item: &ItemRef) -> Result<(), CoreError> {
        let key = format!("sub:{}:remove", item.item);

        match self
            .client
            .delete::<Created>(
                SUBSCRIPTION_ITEM,
                &[item.item.as_str()],
                &[("proration_behavior", PRORATE)],
                &key,
            )
            .await
        {
            Ok(_) => Ok(()),
            Err(failed) if failed.is_gone() => Ok(()),
            Err(failed) if failed.is_last_item() => Ok(cancel(&self.client, item).await?),
            Err(failed) => Err(BillingError::from(failed).into()),
        }
    }
}
