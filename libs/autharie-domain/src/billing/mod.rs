pub mod account;
pub mod accounts;
pub mod cadence;
pub mod card;
pub mod catalogue;
pub mod closing;
pub mod collection;
pub mod events;
pub mod lifecycle;
pub mod money;
pub mod offers_admin;
pub mod period;
pub mod ports;
pub mod rating;
pub mod sending;
pub mod statement;
pub mod subscription;
pub mod suspension;
pub mod tier;

pub use account::{
    BillingAccount, BillingAddress, BillingAddressInput, BillingDetails, BillingEmail, BillingName,
    CountryCode, PaymentMethodStatus, ProviderCustomerId, Siren, VatNumber, require_complete,
};
pub use cadence::{BillingCadence, CadenceSchedule, EndReason};
pub use card::{CardSummary, CardSummaryInput};
pub use catalogue::{
    BillingUnit, CatalogueOffer, CatalogueRefs, PaymentCatalogue, ProviderPriceId,
    ProviderProductId,
};
pub use events::{ProviderEvent, ProviderEventId, ProviderEventKind, ProviderPaymentMethodId};
pub use money::Money;
pub use offers_admin::{NewOffer, OfferChanges, OfferOverview};
pub use period::BillingPeriod;
pub use rating::{FirstInvoice, estimate, first_invoice, rate};
pub use statement::{
    ProviderInvoice, ProviderInvoiceId, Statement, StatementId, StatementLine, StatementParts,
    StatementStatus,
};
pub use subscription::{
    Segment, Subscription, SubscriptionId, SubscriptionParts, SubscriptionTerms,
};
pub use suspension::{BillingSuspension, BillingSuspensionId};
pub use tier::{Hosting, OfferVisibility, StockedTier, Tier, TierCode, TierLimits};

use thiserror::Error;
use uuid::Uuid;

use crate::{
    dataplane::value_objects::{DataPlaneMode, DeploymentResources},
    offers::{DatabasePlacement, Offer},
};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BillingError {
    #[error("'{value}' is not a billing period, expected YYYY-MM")]
    InvalidPeriod { value: String },

    #[error("'{value}' is not a tier code")]
    InvalidTierCode { value: String },

    #[error("'{value}' is not a hosting")]
    InvalidHosting { value: String },

    #[error("'{value}' is not an offer availability")]
    InvalidAvailability { value: String },

    #[error("'{value}' is not a billing unit")]
    InvalidBillingUnit { value: String },

    #[error("'{value}' is not a payment method status")]
    InvalidPaymentMethodStatus { value: String },

    #[error("'{value}' is not a billing cadence, expected monthly or hourly")]
    InvalidBillingCadence { value: String },

    #[error("'{value}' is not a subscription end reason")]
    InvalidEndReason { value: String },

    #[error("'{value}' is not a statement status")]
    InvalidStatementStatus { value: String },

    #[error("invalid {field}: {reason}")]
    InvalidBillingDetails {
        field: &'static str,
        reason: &'static str,
    },

    #[error("'{value}' is not a valid provider reference")]
    InvalidProviderReference { value: String },

    #[error("a tier is required: pick one of the catalogue")]
    TierRequired,
    #[error("the organisation has no billing account: give its name, e-mail and address first")]
    NoBillingAccount,
    #[error("there is no statement for {period}")]
    StatementNotFound { period: String },
    #[error("tier '{code}' does not exist")]
    TierNotFound { code: String },

    #[error("invalid {field}: {reason}")]
    InvalidOffer {
        field: &'static str,
        reason: &'static str,
    },

    #[error("offer '{code}' does not exist")]
    OfferNotFound { code: String },

    #[error("offer '{code}' already exists")]
    OfferCodeTaken { code: String },

    #[error("offer '{code}' is held by {subscriptions} open subscriptions")]
    OfferInUse { code: String, subscriptions: usize },

    #[error(
        "offer '{code}' was held by {subscriptions} past subscriptions and is part of their history: hide it instead"
    )]
    OfferHasHistory { code: String, subscriptions: usize },

    #[error("offer '{code}' is a legacy offer and cannot be changed")]
    OfferIsLegacy { code: String },

    #[error("the payment catalogue is unavailable: {message}")]
    CatalogueUnavailable { message: String },

    #[error("tier '{code}' cannot be selected")]
    TierNotSelectable { code: String },

    #[error("tier '{code}' does not allow the {engine} engine")]
    TierDisallowsEngine { code: String, engine: String },

    #[error("tier '{code}' does not allow {hosting} hosting")]
    TierDisallowsHosting { code: String, hosting: String },

    #[error("the {offer} offer is retired: a new tier cannot use it")]
    RetiredOffer { offer: String },

    #[error(
        "a paid tier needs a complete billing account: a name, an e-mail, an address and a valid payment method"
    )]
    AccountIncomplete,

    #[error("subscription {id} is already closed")]
    SubscriptionClosed { id: Uuid },

    #[error("a subscription cannot end before it starts")]
    SubscriptionEndsBeforeStart,

    #[error("deployment {deployment} has no open subscription")]
    NoOpenSubscription { deployment: Uuid },

    #[error("statement {id} cannot go from {from} to {to}")]
    InvalidStatementTransition { id: Uuid, from: String, to: String },

    #[error("the signature of the provider event is invalid")]
    InvalidEventSignature,

    #[error("invoice {invoice} is not recorded yet, the event will be retried")]
    InvoiceNotRecordedYet { invoice: String },

    /// Amounts are in minor units, `None` when the provider gave none.
    #[error(
        "invoice {invoice} does not match its statement: it amounts to {}, the statement to {expected}",
        found.map_or("an unknown sum".to_string(), |found| found.to_string())
    )]
    InvoiceMismatch {
        invoice: String,
        expected: i64,
        found: Option<i64>,
    },

    #[error("payment provider failure: {reason}")]
    Provider { reason: String },

    #[error("billing is not configured")]
    NotConfigured,

    #[error("moving a deployment from a {from} database to a {to} one is not available yet")]
    DatabasePlacementChange {
        from: DatabasePlacement,
        to: DatabasePlacement,
    },

    #[error("moving a deployment from a {from} data plane to a {to} one is not available yet")]
    DataPlaneModeChange {
        from: DataPlaneMode,
        to: DataPlaneMode,
    },

    #[error("moving a deployment to the cluster of the {to} offer is not available yet")]
    ClusterChange { to: Offer },

    #[error("resizing a {hosting} deployment is not available yet")]
    ResizeNotAvailable { hosting: Hosting },

    #[error(
        "the data plane has no room for the size of this tier: {} millicores of CPU, {} MiB of memory and {} GiB of storage",
        .wanted.cpu_millis, .wanted.memory_mib, .wanted.storage_gib
    )]
    NoRoomToResize { wanted: DeploymentResources },
}
