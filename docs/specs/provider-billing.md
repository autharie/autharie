# The payment provider bills paid deployments

## Problem

Offers exist in the provider's catalogue, but invoices still carry free-form amounts that Autharie rates itself at the end of the month, and the provider never learns that a deployment was created. A paid deployment should be a subscription at the provider from its creation, billed from the offer's catalogue price.

## Decision

The provider is the billing engine for deployments on an editor offer that costs more than zero. Autharie keeps the subscription rows, the billing account and the statements, and mirrors the provider's invoices into statements.

- One provider subscription per organisation, one item per paid deployment, priced with the offer's catalogue price. The first paid deployment creates the subscription; later ones add an item; a price change swaps the item's price; a deletion removes the item (the subscription is cancelled with its last item). Additions and removals are prorated by the provider.
- Only offers with a price above zero and a catalogue price are sent to the provider. Free deployments, and deployments on legacy offers, never touch it and keep today's behaviour (Autharie rates them, issues the ad-hoc invoice).
- Order on creation: the provider call comes before the subscription row is written, inside the creation unit of work. If it fails nothing exists (no deployment, no row). If a later step fails after the provider call, the item is removed again, best effort and logged.
- A paid deployment is refused while the organisation has no complete billing account and valid payment method (the existing `require_paying` rule), before any provider call.
- The provider bills in advance for the coming month and prorates changes inside it: one invoice per organisation per month with one line per deployment. This replaces the current in-arrears model for provider-managed deployments only.
- Statements for provider-managed lines are created from the provider's invoice events, not by our month-end rating. Statement status follows the invoice (sent, paid, payment failed, uncollectible), so suspension on failed payment keeps working through the existing collection rules.
- Statements that mix legacy and provider-managed lines are not produced: a statement is either provider-managed or rated by us. An organisation with both gets one statement of each kind for a period.
- With billing disabled there is no provider: nothing changes.
- The word of the provider's name stays inside its adapter crate.

## Contracts

Domain (`autharie-domain`, billing):
- `ProviderSubscriptionId`, `ProviderSubscriptionItemId`: opaque references, same shape as `ProviderCustomerId`.
- `ItemRef { subscription, item }`.
- `PaymentSubscriptions` port: `add_deployment(customer, existing: Option<&ProviderSubscriptionId>, deployment, price: &ProviderPriceId) -> ItemRef`; `change_price(&ItemRef, &ProviderPriceId)`; `remove_deployment(&ItemRef)`. The adapter tags each item with the deployment id so an invoice line can be traced back.
- `Subscription` carries `provider_item: Option<ItemRef>`; the billing account carries the organisation's `provider_subscription: Option<ProviderSubscriptionId>`.
- `SubscriptionLifecycle` takes the port: `open`, `change` and `close_open` call it for provider-managed terms only.
- `ProviderEventKind` gains the invoice lines and period on invoice events that have no statement id.
- `Statement::from_provider_invoice(...)`.

## Acceptance

- A1. Creating a deployment on an editor offer priced above zero, with a valid payment method, creates the organisation's provider subscription with one item at the offer's catalogue price; the subscription row stores the item reference.
- A2. A second paid deployment of the same organisation adds an item to the same provider subscription.
- A3. Creating a deployment on a free editor offer, or on a legacy offer, makes no provider call.
- A4. Creating a paid deployment without a valid payment method is refused before any provider call and creates nothing.
- A5. A provider failure during creation answers 502 (402 for a refused payment) and leaves no deployment and no subscription row.
- A6. A failure after the provider call removes the provider item again.
- A7. Changing a deployment to another paid offer swaps the item's price; to a free offer removes the item; from free to paid adds one.
- A8. Deleting a deployment removes its item, and cancels the provider subscription when it was the last.
- A9. A paid provider invoice event creates a statement with one line per deployment, in status sent, and the matching paid event moves it to paid.
- A10. A failed payment on a provider invoice marks the statement payment failed and the existing suspension rules apply.
- A11. Month-end closing does not rate or invoice provider-managed subscriptions; legacy subscriptions are rated and invoiced as before.
- A12. The same provider event delivered twice is applied once.
- A13. With billing disabled nothing is sent and creation behaves as today.
- A14. `rg -i stripe` over the domain, handlers and openapi.json shows only the existing webhook header name.
- A15. `cargo fmt --check`, `cargo clippy -D warnings` and `cargo test` pass; the two known `billing_events` failures on main are the only red tests.

## Workstreams (stacked PRs, each on the previous)

1. Domain, storage and lifecycle: port, references, migration, lifecycle integration, creation/change/delete wiring, refusals. Tested with a fake port.
2. Provider adapter and wiring: the subscription and item calls, tagging, invoice event parsing with lines, `AppState` wiring.
3. Statements: created from provider invoices, closing and sending skip provider-managed subscriptions, collection resolves statements by invoice.

## Out of scope

Tax, several currencies, proration previews in the console, refunds, a console view of provider invoices, moving legacy organisations onto provider billing.
