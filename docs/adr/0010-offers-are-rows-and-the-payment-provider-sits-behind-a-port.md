# 0010. Offers are rows and the payment provider sits behind a port

Status: proposed
Date: 2026-12-07

## Context
Offers were five constants and the billing tiers were rows with no writer. Staff need to create and retire offers without a release, and the payment provider's catalogue must follow. `PaymentProvider` already hides the provider for customers and invoices.

## Decision
An offer is a `billing_tiers` row, extended with a description, limits and a sizing profile. A new `PaymentCatalogue` port creates, updates, reprices and archives the matching product and price; the provider adapter is its only implementation. The provider is called before our row is written on create, and the row is written first on update and delete inside the transaction, so a provider failure leaves our data as it was.

## Alternatives rejected
- A new `offers` table beside tiers: two sources of truth for price and subscriptions already point at tiers.
- Syncing in the background from an outbox: more moving parts for rare staff actions, and the screen would show a state the provider does not have.
- Calling the provider from the console: the credentials and the rules belong to the control plane.

## Consequences
- Gains: offers change without a release; one port to fake in tests; the domain and API never name the provider.
- Costs: a provider call inside the request, so a slow provider slows a staff action; a crash between the provider call and the commit can leave an archived provider object whose row survives, healed by retrying.
- What becomes harder: renaming a code, which the provider's objects are keyed on.
