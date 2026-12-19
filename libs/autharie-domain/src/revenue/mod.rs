pub mod organisation;
pub mod ports;
pub mod service;

use std::collections::HashMap;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Serialize, Serializer};
use thiserror::Error;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::organisation::OrganisationId;

pub use organisation::{OrganisationRevenue, OrganisationStatement, OrganisationSubscription};

pub const RECENT_EVENTS: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RevenueError {
    #[error("{field}: {reason}")]
    Invalid { field: &'static str, reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RevenueWindow {
    Days30,
    Days90,
    Days365,
}

impl RevenueWindow {
    pub const DEFAULT: Self = Self::Days30;

    pub fn days(self) -> u32 {
        match self {
            Self::Days30 => 30,
            Self::Days90 => 90,
            Self::Days365 => 365,
        }
    }

    pub fn start(self, as_of: DateTime<Utc>) -> DateTime<Utc> {
        as_of - Duration::days(i64::from(self.days()))
    }
}

impl TryFrom<u32> for RevenueWindow {
    type Error = RevenueError;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        match value {
            30 => Ok(Self::Days30),
            90 => Ok(Self::Days90),
            365 => Ok(Self::Days365),
            _ => Err(RevenueError::Invalid {
                field: "days",
                reason: "must be 30, 90 or 365".to_string(),
            }),
        }
    }
}

impl Serialize for RevenueWindow {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u32(self.days())
    }
}

impl utoipa::PartialSchema for RevenueWindow {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
        utoipa::openapi::ObjectBuilder::new()
            .schema_type(utoipa::openapi::schema::Type::Integer)
            .enum_values(Some([30, 90, 365]))
            .into()
    }
}

impl ToSchema for RevenueWindow {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct Figures {
    pub mrr_minor: i64,
    pub customers: u64,
}

impl Figures {
    pub fn arpa_minor(&self) -> i64 {
        i64::try_from(self.customers)
            .ok()
            .filter(|customers| *customers > 0)
            .map_or(0, |customers| self.mrr_minor / customers)
    }

    pub fn arr_minor(&self) -> i64 {
        self.mrr_minor * 12
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OfferRevenue {
    pub tier_code: String,
    pub name: String,
    pub offer: String,
    pub monthly_price_minor: i64,
    pub subscriptions: u64,
    pub customers: u64,
    pub mrr_minor: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct SeriesPoint {
    pub date: NaiveDate,
    pub mrr_minor: i64,
    pub customers: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct Movement {
    pub new_minor: i64,
    pub expansion_minor: i64,
    pub contraction_minor: i64,
    pub churn_minor: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    New,
    Changed,
    Ended,
    PaymentFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RevenueEvent {
    pub kind: EventKind,
    pub organisation_id: OrganisationId,
    pub organisation_name: String,
    pub tier_code: Option<String>,
    pub tier_name: Option<String>,
    pub amount_minor: i64,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscriptionRow {
    pub deployment_id: Uuid,
    pub organisation_id: OrganisationId,
    pub organisation_name: String,
    pub tier_code: String,
    pub tier_name: String,
    pub monthly_price_minor: i64,
    pub starts_at: DateTime<Utc>,
    pub ends_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedPayment {
    pub organisation_id: OrganisationId,
    pub organisation_name: String,
    pub total_minor: i64,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Revenue {
    pub as_of: DateTime<Utc>,
    pub days: RevenueWindow,
    pub mrr_minor: i64,
    pub arr_minor: i64,
    pub customers: u64,
    pub arpa_minor: i64,
    pub previous: Figures,
    pub offers: Vec<OfferRevenue>,
    pub series: Vec<SeriesPoint>,
    pub movement: Movement,
    pub events: Vec<RevenueEvent>,
}

pub struct RevenueInputs {
    pub as_of: DateTime<Utc>,
    pub window: RevenueWindow,
    pub current: Figures,
    pub previous: Figures,
    pub offers: Vec<OfferRevenue>,
    pub series: Vec<SeriesPoint>,
    pub subscriptions: Vec<SubscriptionRow>,
    pub failed: Vec<FailedPayment>,
}

pub fn series_instants(
    as_of: DateTime<Utc>,
    window: RevenueWindow,
) -> Vec<(NaiveDate, DateTime<Utc>)> {
    let last = as_of.date_naive();
    let first = window.start(as_of).date_naive();

    first
        .iter_days()
        .take_while(|date| *date <= last)
        .map(|date| {
            let instant = if date == last {
                as_of
            } else {
                date.and_time(chrono::NaiveTime::MIN).and_utc()
            };
            (date, instant)
        })
        .collect()
}

pub fn classify(
    subscriptions: &[SubscriptionRow],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> (Movement, Vec<RevenueEvent>) {
    let in_window = |at: DateTime<Utc>| at > from && at <= to;

    let mut by_deployment: HashMap<Uuid, Vec<&SubscriptionRow>> = HashMap::new();
    for row in subscriptions
        .iter()
        .filter(|row| row.monthly_price_minor > 0)
    {
        by_deployment
            .entry(row.deployment_id)
            .or_default()
            .push(row);
    }

    let mut movement = Movement::default();
    let mut events = Vec::new();

    for row in by_deployment.values().flatten() {
        let siblings = &by_deployment[&row.deployment_id];

        if in_window(row.starts_at) {
            let predecessor = siblings
                .iter()
                .find(|other| other.ends_at == Some(row.starts_at));

            let (kind, amount) = match predecessor {
                None => {
                    movement.new_minor += row.monthly_price_minor;
                    (EventKind::New, row.monthly_price_minor)
                }
                Some(before) => {
                    let delta = row.monthly_price_minor - before.monthly_price_minor;
                    if delta > 0 {
                        movement.expansion_minor += delta;
                    } else {
                        movement.contraction_minor -= delta;
                    }
                    (EventKind::Changed, delta)
                }
            };

            events.push(event_of(kind, row, amount, row.starts_at));
        }

        if let Some(ends_at) = row.ends_at
            && in_window(ends_at)
            && !siblings.iter().any(|other| other.starts_at == ends_at)
        {
            movement.churn_minor += row.monthly_price_minor;
            events.push(event_of(
                EventKind::Ended,
                row,
                -row.monthly_price_minor,
                ends_at,
            ));
        }
    }

    (movement, events)
}

fn event_of(
    kind: EventKind,
    row: &SubscriptionRow,
    amount_minor: i64,
    at: DateTime<Utc>,
) -> RevenueEvent {
    RevenueEvent {
        kind,
        organisation_id: row.organisation_id,
        organisation_name: row.organisation_name.clone(),
        tier_code: Some(row.tier_code.clone()),
        tier_name: Some(row.tier_name.clone()),
        amount_minor,
        at,
    }
}

impl Revenue {
    pub fn assemble(inputs: RevenueInputs) -> Self {
        let from = inputs.window.start(inputs.as_of);
        let (movement, mut events) = classify(&inputs.subscriptions, from, inputs.as_of);

        events.extend(inputs.failed.into_iter().map(|payment| RevenueEvent {
            kind: EventKind::PaymentFailed,
            organisation_id: payment.organisation_id,
            organisation_name: payment.organisation_name,
            tier_code: None,
            tier_name: None,
            amount_minor: -payment.total_minor,
            at: payment.at,
        }));
        events.sort_by(|a, b| {
            b.at.cmp(&a.at)
                .then_with(|| a.organisation_id.0.cmp(&b.organisation_id.0))
                .then_with(|| (a.kind as u8).cmp(&(b.kind as u8)))
        });
        events.truncate(RECENT_EVENTS);

        let mut offers = inputs.offers;
        offers.sort_by(|a, b| {
            b.mrr_minor
                .cmp(&a.mrr_minor)
                .then_with(|| a.tier_code.cmp(&b.tier_code))
        });

        Self {
            as_of: inputs.as_of,
            days: inputs.window,
            mrr_minor: inputs.current.mrr_minor,
            arr_minor: inputs.current.arr_minor(),
            customers: inputs.current.customers,
            arpa_minor: inputs.current.arpa_minor(),
            previous: inputs.previous,
            offers,
            series: inputs.series,
            movement,
            events,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-01T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
            + Duration::days(day - 1)
    }

    fn row(
        deployment: u128,
        tier: &str,
        price: i64,
        starts: i64,
        ends: Option<i64>,
    ) -> SubscriptionRow {
        SubscriptionRow {
            deployment_id: Uuid::from_u128(deployment),
            organisation_id: OrganisationId(Uuid::from_u128(deployment + 1000)),
            organisation_name: format!("org {deployment}"),
            tier_code: tier.to_string(),
            tier_name: tier.to_uppercase(),
            monthly_price_minor: price,
            starts_at: at(starts),
            ends_at: ends.map(at),
        }
    }

    fn inputs(
        current: Figures,
        subscriptions: Vec<SubscriptionRow>,
        failed: Vec<FailedPayment>,
    ) -> RevenueInputs {
        RevenueInputs {
            as_of: at(28),
            window: RevenueWindow::Days30,
            current,
            previous: Figures {
                mrr_minor: 0,
                customers: 0,
            },
            offers: vec![],
            series: vec![],
            subscriptions,
            failed,
        }
    }

    fn none() -> Figures {
        Figures {
            mrr_minor: 0,
            customers: 0,
        }
    }

    #[test]
    fn spec_platform_revenue_1_only_30_90_and_365_are_windows() {
        assert_eq!(RevenueWindow::try_from(30), Ok(RevenueWindow::Days30));
        assert_eq!(RevenueWindow::try_from(90), Ok(RevenueWindow::Days90));
        assert_eq!(RevenueWindow::try_from(365), Ok(RevenueWindow::Days365));
        for refused in [0, 1, 29, 31, 45, 366] {
            assert!(RevenueWindow::try_from(refused).is_err(), "{refused}");
        }
        assert_eq!(RevenueWindow::DEFAULT, RevenueWindow::Days30);
    }

    #[test]
    fn spec_platform_revenue_2_arr_and_arpa_follow_mrr_and_customers() {
        let revenue = Revenue::assemble(inputs(
            Figures {
                mrr_minor: 1000,
                customers: 3,
            },
            vec![],
            vec![],
        ));

        assert_eq!(revenue.arr_minor, 12000);
        assert_eq!(revenue.arpa_minor, 333);
        assert_eq!(revenue.mrr_minor, 1000);
        assert_eq!(revenue.customers, 3);
    }

    #[test]
    fn spec_platform_revenue_2_no_customer_means_an_arpa_of_zero() {
        let revenue = Revenue::assemble(inputs(none(), vec![], vec![]));

        assert_eq!(revenue.arpa_minor, 0);
        assert_eq!(revenue.arr_minor, 0);
    }

    #[test]
    fn spec_platform_revenue_2_offers_are_sorted_by_mrr_then_code() {
        let offer = |code: &str, mrr| OfferRevenue {
            tier_code: code.to_string(),
            name: code.to_string(),
            offer: "standard".to_string(),
            monthly_price_minor: 100,
            subscriptions: 1,
            customers: 1,
            mrr_minor: mrr,
        };
        let mut given = inputs(none(), vec![], vec![]);
        given.offers = vec![offer("b", 0), offer("c", 500), offer("a", 0)];

        let codes: Vec<_> = Revenue::assemble(given)
            .offers
            .into_iter()
            .map(|offer| offer.tier_code)
            .collect();

        assert_eq!(codes, ["c", "a", "b"]);
    }

    #[test]
    fn spec_platform_revenue_3_free_subscriptions_count_in_nothing() {
        let revenue = Revenue::assemble(inputs(
            none(),
            vec![
                row(1, "free", 0, 20, None),
                row(2, "free", 0, 10, Some(20)),
                row(2, "pro", 900, 20, Some(25)),
                row(2, "free", 0, 25, None),
            ],
            vec![],
        ));

        assert_eq!(revenue.movement.new_minor, 900);
        assert_eq!(revenue.movement.churn_minor, 900);
        let kinds: Vec<_> = revenue.events.iter().map(|event| event.kind).collect();
        assert_eq!(kinds, [EventKind::Ended, EventKind::New]);
    }

    #[test]
    fn spec_platform_revenue_3_only_free_subscriptions_leave_no_trace() {
        let revenue = Revenue::assemble(inputs(
            none(),
            vec![row(1, "free", 0, 20, None), row(1, "free", 0, 10, Some(20))],
            vec![],
        ));

        assert_eq!(revenue.movement, Movement::default());
        assert!(revenue.events.is_empty());
    }

    #[test]
    fn spec_platform_revenue_4_an_upgrade_is_one_changed_event_and_an_expansion() {
        let revenue = Revenue::assemble(inputs(
            none(),
            vec![
                row(1, "pro", 900, -40, Some(20)),
                row(1, "max", 2000, 20, None),
            ],
            vec![],
        ));

        assert_eq!(
            revenue.movement,
            Movement {
                new_minor: 0,
                expansion_minor: 1100,
                contraction_minor: 0,
                churn_minor: 0,
            }
        );
        assert_eq!(revenue.events.len(), 1);
        assert_eq!(revenue.events[0].kind, EventKind::Changed);
        assert_eq!(revenue.events[0].amount_minor, 1100);
        assert_eq!(revenue.events[0].tier_code.as_deref(), Some("max"));
    }

    #[test]
    fn spec_platform_revenue_4_a_downgrade_is_a_contraction_counted_positive() {
        let revenue = Revenue::assemble(inputs(
            none(),
            vec![
                row(1, "max", 2000, -40, Some(20)),
                row(1, "pro", 900, 20, None),
            ],
            vec![],
        ));

        assert_eq!(revenue.movement.contraction_minor, 1100);
        assert_eq!(revenue.movement.expansion_minor, 0);
        assert_eq!(revenue.movement.new_minor, 0);
        assert_eq!(revenue.movement.churn_minor, 0);
        assert_eq!(revenue.events[0].amount_minor, -1100);
    }

    #[test]
    fn spec_platform_revenue_4_a_change_at_the_same_price_is_an_event_without_movement() {
        let revenue = Revenue::assemble(inputs(
            none(),
            vec![row(1, "a", 900, -40, Some(20)), row(1, "b", 900, 20, None)],
            vec![],
        ));

        assert_eq!(revenue.movement, Movement::default());
        assert_eq!(revenue.events.len(), 1);
        assert_eq!(revenue.events[0].kind, EventKind::Changed);
        assert_eq!(revenue.events[0].amount_minor, 0);
    }

    #[test]
    fn spec_platform_revenue_4_a_start_before_the_window_is_not_new() {
        let revenue =
            Revenue::assemble(inputs(none(), vec![row(1, "pro", 900, -40, None)], vec![]));

        assert_eq!(revenue.movement, Movement::default());
        assert!(revenue.events.is_empty());
    }

    #[test]
    fn spec_platform_revenue_4_a_first_paid_subscription_is_new() {
        let revenue = Revenue::assemble(inputs(none(), vec![row(1, "pro", 900, 20, None)], vec![]));

        assert_eq!(revenue.movement.new_minor, 900);
        assert_eq!(revenue.events[0].kind, EventKind::New);
        assert_eq!(revenue.events[0].amount_minor, 900);
    }

    #[test]
    fn spec_platform_revenue_5_a_deployment_that_stops_paying_is_one_ended_event() {
        let revenue = Revenue::assemble(inputs(
            none(),
            vec![row(1, "pro", 900, -40, Some(20))],
            vec![],
        ));

        assert_eq!(revenue.movement.churn_minor, 900);
        assert_eq!(revenue.movement.new_minor, 0);
        assert_eq!(revenue.events.len(), 1);
        assert_eq!(revenue.events[0].kind, EventKind::Ended);
        assert_eq!(revenue.events[0].amount_minor, -900);
        assert_eq!(revenue.events[0].at, at(20));
    }

    #[test]
    fn spec_platform_revenue_5_a_gap_between_two_paid_subscriptions_is_an_end_and_a_new() {
        let revenue = Revenue::assemble(inputs(
            none(),
            vec![
                row(1, "pro", 900, -40, Some(15)),
                row(1, "pro", 900, 18, None),
            ],
            vec![],
        ));

        assert_eq!(revenue.movement.churn_minor, 900);
        assert_eq!(revenue.movement.new_minor, 900);
        assert_eq!(revenue.events.len(), 2);
    }

    #[test]
    fn spec_platform_revenue_6_the_series_has_one_point_per_day_and_ends_at_as_of() {
        for window in [
            RevenueWindow::Days30,
            RevenueWindow::Days90,
            RevenueWindow::Days365,
        ] {
            let as_of = at(28);
            let instants = series_instants(as_of, window);

            assert_eq!(instants.len(), window.days() as usize + 1);
            assert_eq!(instants.last().unwrap().1, as_of);
            assert_eq!(instants.last().unwrap().0, as_of.date_naive());
            assert_eq!(instants[0].0, window.start(as_of).date_naive());
            assert_eq!(
                instants[0].1,
                window
                    .start(as_of)
                    .date_naive()
                    .and_time(chrono::NaiveTime::MIN)
                    .and_utc()
            );
            assert!(instants.windows(2).all(|pair| pair[0].1 < pair[1].1));
        }
    }

    #[test]
    fn spec_platform_revenue_7_events_are_newest_first_capped_at_twenty_with_failures() {
        let subscriptions = (0..25)
            .map(|index| row(index, "pro", 900, 1 + (index % 27) as i64, None))
            .collect();
        let failed = vec![FailedPayment {
            organisation_id: OrganisationId(Uuid::from_u128(7)),
            organisation_name: String::new(),
            total_minor: 4200,
            at: at(28),
        }];

        let revenue = Revenue::assemble(inputs(none(), subscriptions, failed));

        assert_eq!(revenue.events.len(), RECENT_EVENTS);
        assert!(
            revenue
                .events
                .windows(2)
                .all(|pair| pair[0].at >= pair[1].at)
        );
        assert_eq!(revenue.events[0].kind, EventKind::PaymentFailed);
        assert_eq!(revenue.events[0].amount_minor, -4200);
        assert_eq!(revenue.events[0].tier_code, None);
        assert_eq!(revenue.events[0].tier_name, None);
        assert_eq!(revenue.events[0].organisation_name, "");
    }

    #[test]
    fn spec_platform_revenue_7_the_written_event_is_what_the_console_reads() {
        let revenue = Revenue::assemble(inputs(
            none(),
            vec![],
            vec![FailedPayment {
                organisation_id: OrganisationId(Uuid::from_u128(7)),
                organisation_name: "Acme".to_string(),
                total_minor: 4200,
                at: at(28),
            }],
        ));

        let written = serde_json::to_value(&revenue).unwrap();

        assert_eq!(written["days"], 30);
        assert_eq!(written["events"][0]["kind"], "payment_failed");
        assert_eq!(written["events"][0]["tier_code"], serde_json::Value::Null);
        assert_eq!(written["events"][0]["amount_minor"], -4200);
    }
}
