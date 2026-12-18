# Billing cadence per organisation

Spec id: `cadence`. Acceptance tags are `@spec-cadence-<n>`.

## Goal

An organisation is billed either by the month (a started month is due in full) or by the hour (prorated to the second, as today). New organisations are billed by the month. Platform staff switch an organisation from the backoffice, and the switch applies from the next month.

## Context

- Rating (`billing/rating.rs`) prorates each subscription's monthly price to the second it covers in the period. A deployment deleted on the 3rd pays three days.
- Taking OVH nodes by the month lowers the node cost, but the node is then paid for the whole month even if the deployment goes away. A customer who deletes mid-month must then owe the rest of the month.
- A subscription ends for four reasons today, none of them stored: deletion of the deployment (`application/deployment/mod.rs`, two paths), a tier change (`SubscriptionLifecycle::change`, closed then succeeded), a failed build (`pooled/queue.rs`, `@spec-offers-26`), a suspension for non-payment (`Collection::stop_billable`).
- Backoffice prior art: `PUT /platform/organisations/{id}/plan`, right `PlatformRight::ActOnTenant`, audited.

Decisions taken on 2026-12-18:

- Monthly: the first month is prorated from the opening; after that, a started month is due in full. A deletion mid-month bills until the end of that month.
- Monthly applies only to a deletion. A tier change, a failed build and a suspension stay prorated.
- A switch made by staff applies from the first day of the next month. The current month keeps its cadence.
- Organisations that exist when this ships stay hourly. Organisations created afterwards are monthly.
- No grace rule on the customer side: a deletion late in the month does not make the next month due. A node OVH bills for an extra month because its teardown slipped past the 1st is Autharie's cost (at most one monthly node price), watched by an alert instead.

## Glossary

| Term | Definition | Rejected synonym |
| --- | --- | --- |
| billing cadence | How an organisation's subscriptions are rated: `monthly` or `hourly`. | billing mode, frequency |
| monthly | A started month is due in full, except the first month, prorated from the opening. | |
| hourly | Prorated to the second the subscription covers, today's rule. | usage |
| end reason | Why a subscription ended: `deletion`, `tier_change`, `build_failure`, `suspension`. | |

## Invariants

- The cadence of a period is fixed before the period starts: a switch never changes a period already begun. [test]
- An organisation has exactly one cadence for a period: rows are keyed by organisation and first period. [type + primary key]
- Monthly never bills a month the subscription did not touch, and never bills before the opening. [test, property]
- Only a subscription that ended by `deletion`, or is still open, is extended to the period's end. [type: `EndReason` enum; test]
- A subscription closed before this ships has no end reason and is rated hourly. [test]
- Hourly rating is unchanged: today's rating tests pass untouched. [test]

## Changes

Migration `billing_cadence`:

- Table `billing_cadences (organisation_id UUID, cadence TEXT CHECK (cadence IN ('monthly','hourly')), effective_from TEXT` (period shape `YYYY-MM`, as `billing_statements.period`)`, set_at TIMESTAMPTZ, PRIMARY KEY (organisation_id, effective_from))`.
- One `hourly` row per existing organisation, `effective_from = '2000-01'`. An organisation with no row in force for a period is monthly.
- Column `billing_subscriptions.end_reason TEXT NULL CHECK (end_reason IN ('deletion','tier_change','build_failure','suspension'))`. Null on open rows and on rows closed before this ships. The code always writes one when it closes, because `Subscription::close` requires it.

Domain (`billing`):

- `BillingCadence { Monthly, Hourly }`, default `Monthly`.
- `EndReason { Deletion, TierChange, BuildFailure, Suspension }`. `Subscription::close(at, reason)`; the four call sites pass theirs.
- `rate` and `estimate` take the period's cadence. Monthly: a line of a subscription that is open at the period's end, or ended by `Deletion` in the period, ends at the period's end. Its start is unchanged, so the first month stays prorated.
- Port `BillingCadenceRepository`: `in_force(organisation, period) -> BillingCadence`, `schedule(organisation, cadence, from)`, `of(organisation) -> CadenceSchedule { current, next: Option<(BillingCadence, BillingPeriod)> }`.
- Closing a period and the statement estimate read the cadence in force for that period.

Backoffice (`handlers/platform`), `PlatformRight::ActOnTenant`, audited:

- `GET /platform/organisations/{id}/billing-cadence`: `{ current, next }`.
- `PUT /platform/organisations/{id}/billing-cadence`: `{ cadence }`. Schedules it from the next period. Setting the cadence already in force removes a pending switch.

Customer side: `GET /organisations/{id}/billing/account` gains `cadence` (the current one), so the console can say it.

`make openapi`.

## Out of scope

- The backoffice and billing screens: a later change in the console repository.
- Ordering OVH nodes by the month (`monthlyBilled` on node pools).
- Anniversary-based months, minimum commitments, refunds.
- Rounding hourly to the hour: hourly stays prorated to the second.

## Acceptance

- `@spec-cadence-1` Monthly, opened on the 18th, still open at month's end: the line covers the 18th to the end of the month, prorated.
- `@spec-cadence-2` Monthly, opened in a previous month, deleted on the 3rd: the line covers the whole month, full monthly price.
- `@spec-cadence-3` Monthly, opened on the 18th, deleted on the 19th: the line covers the 18th to the end of the month.
- `@spec-cadence-4` Monthly, tier changed on the 10th, still open: the old tier is prorated to the 10th, the new tier runs from the 10th to the end of the month.
- `@spec-cadence-5` Monthly, build failed one hour after creation: one line covering that hour.
- `@spec-cadence-6` Monthly, suspended for non-payment on the 12th: the line stops on the 12th.
- `@spec-cadence-7` Hourly, deleted on the 3rd: the line stops on the 3rd (today's behaviour).
- `@spec-cadence-8` A subscription closed with no end reason, in a monthly organisation: rated hourly.
- `@spec-cadence-9` An organisation created after the migration has no row and closes its month as monthly; an organisation that existed before closes it as hourly.
- `@spec-cadence-10` Staff set monthly on the 20th of December: December closes hourly, January closes monthly. `GET` shows `current: hourly`, `next: monthly from 2027-01`.
- `@spec-cadence-11` Staff set back the cadence in force before the month ends: no switch is pending and the next month keeps the current cadence.
- `@spec-cadence-12` `PUT` without `ActOnTenant`: 403. With it: 200 and one audit entry. Unknown organisation: 404. Unknown cadence: 400.
- `@spec-cadence-13` The estimate of the current month for a monthly organisation shows an open subscription up to the month's end.
- `@spec-cadence-14` Property: for any subscriptions in a period, monthly bills at least what hourly bills and at most the full monthly price per subscription line.

## Risks

| Risk | Owner |
| --- | --- |
| A customer on monthly deletes on the 1st and owes a full month without warning until the console shows the cadence. | Nathael |
| Production organisations stay hourly: the OVH saving only applies once staff switch them. | Nathael |
| OVH renews a monthly node that still exists on the 1st. A teardown that fails or ends after OVH's cutoff costs one month of node. Needs an alert on a deleted deployment whose OVH cluster still exists after a few minutes (separate change). | Nathael |
| OVH's cutoff on the 1st is not confirmed: an OVHcloud US support article is reported to say 10:00 UTC, older pages say midnight without a timezone. If it falls before 00:00 UTC, a deletion just before our month ends is renewed by OVH and not billed by us. Confirm with OVH support before taking nodes by the month. | Nathael |
| Moving Dev to a higher offer is a deletion plus a new deployment today (in-place change is refused off a shared data plane): on monthly, the customer pays both offers until the end of the month. | Nathael |

## Verify (exit)

```
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
make test
REQUIRE_DATABASE_URL=1 make test-integration
cargo sqlx prepare --workspace -- --all-targets
make openapi
```

Amended: 2026-12-18 `BillingCadenceRepository::of` also takes the current period (`of(organisation, current)`), so the port stays deterministic and testable without reading a clock.
