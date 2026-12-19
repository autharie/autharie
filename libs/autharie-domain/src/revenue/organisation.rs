use chrono::{DateTime, Utc};
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    billing::{EndReason, StatementStatus},
    organisation::OrganisationId,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OrganisationStatement {
    pub period: String,
    pub status: StatementStatus,
    pub total_minor: i64,
    pub hosted_invoice_url: Option<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OrganisationSubscription {
    pub deployment_id: Uuid,
    pub deployment_name: Option<String>,
    pub tier_code: String,
    pub tier_name: String,
    pub monthly_price_minor: i64,
    pub starts_at: DateTime<Utc>,
    pub ends_at: Option<DateTime<Utc>>,
    pub end_reason: Option<EndReason>,
    pub ran: bool,
}

impl OrganisationSubscription {
    fn counts_at(&self, at: DateTime<Utc>) -> bool {
        self.ran
            && self.monthly_price_minor > 0
            && self.starts_at <= at
            && self.ends_at.is_none_or(|ends_at| at < ends_at)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OrganisationRevenue {
    pub organisation_id: OrganisationId,
    pub as_of: DateTime<Utc>,
    pub mrr_minor: i64,
    pub arr_minor: i64,
    pub paying_since: Option<DateTime<Utc>>,
    pub collected_minor: i64,
    pub unpaid_minor: i64,
    pub pending_minor: i64,
    pub statements: Vec<OrganisationStatement>,
    pub subscriptions: Vec<OrganisationSubscription>,
}

impl OrganisationRevenue {
    pub fn assemble(
        organisation_id: OrganisationId,
        as_of: DateTime<Utc>,
        mut statements: Vec<OrganisationStatement>,
        mut subscriptions: Vec<OrganisationSubscription>,
    ) -> Self {
        let mrr_minor = subscriptions
            .iter()
            .filter(|subscription| subscription.counts_at(as_of))
            .map(|subscription| subscription.monthly_price_minor)
            .sum();
        let paying_since = subscriptions
            .iter()
            .filter(|subscription| subscription.ran && subscription.monthly_price_minor > 0)
            .map(|subscription| subscription.starts_at)
            .min();
        let total = |statuses: &[StatementStatus]| {
            statements
                .iter()
                .filter(|statement| statuses.contains(&statement.status))
                .map(|statement| statement.total_minor)
                .sum()
        };
        let collected_minor = total(&[StatementStatus::Paid]);
        let unpaid_minor = total(&[
            StatementStatus::PaymentFailed,
            StatementStatus::Uncollectible,
        ]);
        let pending_minor = total(&[
            StatementStatus::Held,
            StatementStatus::Draft,
            StatementStatus::Sent,
        ]);

        statements.sort_by(|a, b| b.period.cmp(&a.period));
        subscriptions.sort_by_key(|subscription| std::cmp::Reverse(subscription.starts_at));

        Self {
            organisation_id,
            as_of,
            mrr_minor,
            arr_minor: mrr_minor * 12,
            paying_since,
            collected_minor,
            unpaid_minor,
            pending_minor,
            statements,
            subscriptions,
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::Duration;

    use super::*;

    fn at(day: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-01T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
            + Duration::days(day - 1)
    }

    fn subscription(
        price: i64,
        starts: i64,
        ends: Option<i64>,
        ran: bool,
    ) -> OrganisationSubscription {
        OrganisationSubscription {
            deployment_id: Uuid::from_u128(starts as u128),
            deployment_name: Some("main".to_string()),
            tier_code: "pro".to_string(),
            tier_name: "Pro".to_string(),
            monthly_price_minor: price,
            starts_at: at(starts),
            ends_at: ends.map(at),
            end_reason: None,
            ran,
        }
    }

    fn statement(period: &str, status: StatementStatus, total: i64) -> OrganisationStatement {
        OrganisationStatement {
            period: period.to_string(),
            status,
            total_minor: total,
            hosted_invoice_url: None,
            updated_at: at(1),
        }
    }

    fn assemble(
        statements: Vec<OrganisationStatement>,
        subscriptions: Vec<OrganisationSubscription>,
    ) -> OrganisationRevenue {
        OrganisationRevenue::assemble(
            OrganisationId(Uuid::from_u128(1)),
            at(20),
            statements,
            subscriptions,
        )
    }

    #[test]
    fn spec_organisation_revenue_1_the_arr_is_twelve_times_the_mrr() {
        let revenue = assemble(vec![], vec![subscription(900, 1, None, true)]);

        assert_eq!(revenue.mrr_minor, 900);
        assert_eq!(revenue.arr_minor, 10800);
    }

    #[test]
    fn spec_organisation_revenue_2_only_running_paid_current_subscriptions_make_the_mrr() {
        let revenue = assemble(
            vec![],
            vec![
                subscription(900, 1, None, true),
                subscription(500, 2, None, false),
                subscription(700, 3, Some(10), true),
                subscription(0, 4, None, true),
                subscription(300, 25, None, true),
                subscription(100, 5, Some(20), true),
            ],
        );

        assert_eq!(revenue.mrr_minor, 900);
    }

    #[test]
    fn spec_organisation_revenue_3_the_statements_are_summed_by_status() {
        let revenue = assemble(
            vec![
                statement("2026-01", StatementStatus::Paid, 100),
                statement("2026-02", StatementStatus::Paid, 200),
                statement("2026-03", StatementStatus::PaymentFailed, 10),
                statement("2026-04", StatementStatus::Uncollectible, 20),
                statement("2026-05", StatementStatus::Held, 1),
                statement("2026-06", StatementStatus::Draft, 2),
                statement("2026-07", StatementStatus::Sent, 4),
                statement("2026-08", StatementStatus::Zero, 1000),
            ],
            vec![],
        );

        assert_eq!(revenue.collected_minor, 300);
        assert_eq!(revenue.unpaid_minor, 30);
        assert_eq!(revenue.pending_minor, 7);
    }

    #[test]
    fn spec_organisation_revenue_4_statements_come_newest_period_first() {
        let revenue = assemble(
            vec![
                statement("2026-02", StatementStatus::Paid, 1),
                statement("2026-11", StatementStatus::Paid, 1),
                statement("2025-12", StatementStatus::Paid, 1),
            ],
            vec![],
        );

        let periods: Vec<_> = revenue
            .statements
            .iter()
            .map(|s| s.period.as_str())
            .collect();
        assert_eq!(periods, ["2026-11", "2026-02", "2025-12"]);
    }

    #[test]
    fn spec_organisation_revenue_5_subscriptions_come_newest_start_first() {
        let revenue = assemble(
            vec![],
            vec![
                subscription(900, 2, None, true),
                subscription(900, 9, None, true),
                subscription(900, 5, None, true),
            ],
        );

        let starts: Vec<_> = revenue.subscriptions.iter().map(|s| s.starts_at).collect();
        assert_eq!(starts, [at(9), at(5), at(2)]);
    }

    #[test]
    fn spec_organisation_revenue_6_paying_since_is_the_earliest_start_of_a_running_paid_subscription()
     {
        let revenue = assemble(
            vec![],
            vec![
                subscription(900, 8, None, true),
                subscription(900, 3, Some(6), true),
                subscription(900, 1, None, false),
                subscription(0, 2, None, true),
            ],
        );

        assert_eq!(revenue.paying_since, Some(at(3)));
    }

    #[test]
    fn spec_organisation_revenue_7_without_a_running_paid_subscription_there_is_no_paying_since() {
        let revenue = assemble(vec![], vec![subscription(900, 1, None, false)]);

        assert_eq!(revenue.paying_since, None);
        assert_eq!(revenue.mrr_minor, 0);
    }
}
