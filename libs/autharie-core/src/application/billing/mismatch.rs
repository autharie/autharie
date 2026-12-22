use autharie_domain::{
    CoreError,
    billing::{BillingError, BillingPeriod, Statement, StatementId},
    deployments::DeploymentId,
    organisation::OrganisationId,
    signals::{Signal, SignalId, SignalKind, SignalSubject},
};
use chrono::{DateTime, Utc};
use uuid::Uuid;

/// What staff need to know when the invoice of a statement has another amount.
pub(super) struct InvoiceMismatch {
    statement: StatementId,
    organisation: OrganisationId,
    period: BillingPeriod,
    /// A signal is about a deployment: the first one the statement bills.
    deployment: Option<DeploymentId>,
}

impl InvoiceMismatch {
    pub(super) fn of(statement: &Statement) -> Self {
        Self {
            statement: statement.id(),
            organisation: statement.organisation_id(),
            period: statement.period(),
            deployment: statement.lines().first().map(|line| line.deployment_id),
        }
    }

    pub(super) fn dedup_key(&self) -> String {
        format!("invoice-mismatch-{}", self.statement)
    }

    pub(super) fn signal(&self, error: &CoreError, now: DateTime<Utc>) -> Option<Signal> {
        let CoreError::Billing(error @ BillingError::InvoiceMismatch { .. }) = error else {
            return None;
        };

        Some(Signal::open(
            SignalId(Uuid::new_v4()),
            SignalKind::InvoiceMismatch,
            SignalSubject::Deployment {
                id: self.deployment?,
            },
            self.dedup_key(),
            format!(
                "Organisation {}, {}: {error}. The statement stays unsent.",
                self.organisation, self.period
            ),
            now,
        ))
    }
}
