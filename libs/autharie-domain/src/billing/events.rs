use chrono::{DateTime, Utc};

use crate::billing::{
    BillingError, BillingPeriod, Money,
    account::{ProviderCustomerId, provider_reference},
    provider_subscription::ProviderSubscriptionItemId,
    statement::{ProviderInvoiceId, StatementId},
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProviderEventId(String);

impl ProviderEventId {
    pub fn parse(raw: &str) -> Result<Self, BillingError> {
        provider_reference(raw).map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProviderPaymentMethodId(String);

impl ProviderPaymentMethodId {
    pub fn parse(raw: &str) -> Result<Self, BillingError> {
        provider_reference(raw).map(Self)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderInvoiceLine {
    pub item: ProviderSubscriptionItemId,
    pub description: String,
    pub amount: Money,
    pub period_start: DateTime<Utc>,
    pub period_end: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvoiceState {
    Open,
    Paid,
    PaymentFailed,
    Uncollectible,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderEventKind {
    PaymentMethodReady {
        customer: ProviderCustomerId,
        payment_method: ProviderPaymentMethodId,
    },
    InvoicePaid {
        invoice: ProviderInvoiceId,
        statement: Option<StatementId>,
    },
    PaymentFailed {
        invoice: ProviderInvoiceId,
        statement: Option<StatementId>,
    },
    InvoiceUncollectible {
        invoice: ProviderInvoiceId,
        statement: Option<StatementId>,
    },
    SubscriptionInvoice {
        customer: ProviderCustomerId,
        invoice: ProviderInvoiceId,
        period: BillingPeriod,
        lines: Vec<ProviderInvoiceLine>,
        state: InvoiceState,
    },
    Ignored,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEvent {
    pub id: ProviderEventId,
    pub kind: ProviderEventKind,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_subscription_invoice_carries_one_line_per_deployment_and_its_state() {
        let line = |amount| ProviderInvoiceLine {
            item: ProviderSubscriptionItemId::parse("si_1").unwrap(),
            description: "1 x editor".to_string(),
            amount: Money::from_minor(amount),
            period_start: DateTime::UNIX_EPOCH,
            period_end: DateTime::UNIX_EPOCH,
        };
        let invoice = |state| ProviderEventKind::SubscriptionInvoice {
            customer: ProviderCustomerId::parse("cus_1").unwrap(),
            invoice: ProviderInvoiceId::parse("in_1").unwrap(),
            period: BillingPeriod::new(2026, 12).unwrap(),
            lines: vec![line(4900)],
            state,
        };

        assert_eq!(invoice(InvoiceState::Paid), invoice(InvoiceState::Paid));
        assert_ne!(invoice(InvoiceState::Open), invoice(InvoiceState::Paid));
    }

    #[test]
    fn an_event_id_follows_the_provider_reference_rule() {
        assert_eq!(ProviderEventId::parse(" evt_1 ").unwrap().as_str(), "evt_1");

        for raw in ["", "  ", "evt 1", &"e".repeat(256)] {
            assert!(
                matches!(
                    ProviderEventId::parse(raw),
                    Err(BillingError::InvalidProviderReference { .. })
                ),
                "{raw:?}"
            );
        }
    }

    #[test]
    fn a_payment_method_id_follows_the_provider_reference_rule() {
        assert_eq!(
            ProviderPaymentMethodId::parse("pm_1").unwrap().as_str(),
            "pm_1"
        );
        assert!(ProviderPaymentMethodId::parse("").is_err());
        assert!(ProviderPaymentMethodId::parse("pm 1").is_err());
    }

    #[test]
    fn an_invoice_event_is_told_apart_by_the_statement_it_names() {
        let invoice = ProviderInvoiceId::parse("in_1").unwrap();
        let named = StatementId::new();

        let paid = |statement| ProviderEventKind::InvoicePaid {
            invoice: invoice.clone(),
            statement,
        };
        let failed = |statement| ProviderEventKind::PaymentFailed {
            invoice: invoice.clone(),
            statement,
        };
        let lost = |statement| ProviderEventKind::InvoiceUncollectible {
            invoice: invoice.clone(),
            statement,
        };

        assert_eq!(paid(Some(named)), paid(Some(named)));
        assert_ne!(paid(Some(named)), paid(None));
        assert_ne!(failed(Some(named)), failed(Some(StatementId::new())));
        assert_ne!(lost(Some(named)), lost(None));
    }

    #[test]
    fn an_event_carries_its_id_and_its_kind() {
        let event = ProviderEvent {
            id: ProviderEventId::parse("evt_1").unwrap(),
            kind: ProviderEventKind::Ignored,
        };

        assert_eq!(event.kind, ProviderEventKind::Ignored);
        assert_eq!(event.id.as_str(), "evt_1");
    }
}
