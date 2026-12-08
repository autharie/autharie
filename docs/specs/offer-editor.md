# Offer editor in the backoffice

## Problem

Offers are five constants in code (`Offer`, `default_quota`, `Plan::max_instances`) and billing tiers are rows nobody can edit. Launching with one freemium offer, then adding others, takes a release each time, and nothing keeps the payment provider's catalogue in step with ours.

## Decision

Platform staff create, edit and delete offers in the backoffice. An offer is a row in `billing_tiers` (the existing billing tier, extended), not a new concept. The payment provider sees each offer through a `PaymentCatalogue` port; nothing in the API, the UI or the domain names the provider. The five legacy offers stay as rows, not selectable, so existing deployments keep working.

An offer carries:

- `code` (slug, fixed after creation), `name` (the title), `description` (optional).
- `price` in minor units, EUR, and `unit`. The only unit today is `per_deployment_month`: the price is charged per month for each deployment on the offer.
- `limits`: a limit per quota kind, `null` meaning no limit, which is the default. Deployment scope: `users` (end users of the deployment), `mcp_servers`, `policies`, `webhooks`. Organisation scope: `deployments` (live deployments of one organisation).
- `selectable`: offered when creating a deployment.

Offers target the shared data plane and FerrisKey only. The editor has no size or hosting field. Internally an offer keeps a `profile`, one of the five existing sizing profiles, which decides how a deployment on it is placed and sized; the API accepts it, defaults it to `free`, and the console never shows it.

Billing stays monthly, one invoice per organisation per month with one line per deployment (already true, see A9). A price change applies to new subscriptions only; existing subscriptions keep the price they signed (already true). Repricing existing subscribers is out of scope.

## Provider catalogue port

`PaymentCatalogue` in the domain, next to `PaymentProvider`, with: create an offer, update its title and description, replace its price, archive it. It returns opaque `ProviderProductId` and `ProviderPriceId`, stored on the offer. The adapter lives in the existing provider crate and is the only code that knows its wire format.

- Create: provider first (idempotent on the offer code), then our row. A provider failure creates nothing.
- Update of title or description: provider product updated, then our row. A price change creates a new provider price, archives the old one and stores the new id.
- Delete: provider price and product archived, then our row deleted.
- With billing disabled there is no catalogue: create, update and delete answer 503 like the other billing endpoints, and reads still work.
- Any provider failure answers 502 and leaves our row as it was. Provider calls run inside the request; these are rare staff actions.
- A zero price is mirrored too.

## Endpoints (platform, JSON)

- `GET /platform/offers`: every offer, with `subscriptions` (live subscriptions on it). `ViewEstate`.
- `POST /platform/offers`, `PUT /platform/offers/{code}`, `DELETE /platform/offers/{code}`. `OperateFleet`.
- `GET /offers`: selectable offers only, readable by any signed-in member, for the new deployment dialog.
- Unknown code 404. Duplicate code 409. A malformed field 400 naming the field.
- Delete while any open subscription uses the offer answers 409 with the count.

## Enforcement

A row has a `legacy` flag: true for the five seeded rows, false for any row created in the editor. A legacy offer behaves exactly as today (code defaults, plan constants). For an editor offer only its own limits apply, `null` meaning no limit, plus any organisation override; the organisation's plan constant is not consulted.

- `limits.deployments` replaces the plan constant in `require_organisation_room` for the deployment being created; the creating offer's limit is the one applied.
- `mcp_servers`, `policies`, `webhooks` replace `default_quota(offer, kind)`; an organisation override still wins.
- `users` is stored and shown, and stays measured, not enforced (as `QuotaKind::Users` is today). Enforcing it is a follow-up.

## Console

- Backoffice page "Offers": list with price and unit, subscriptions count, create and edit sheet (title, description, price, unit, limits with "no limit" default, selectable), delete with confirmation. A refused delete shows how many deployments hold the offer.
- New deployment dialog: one selectable offer, name only, no table and no price block. Two or more, a comparison table of the offers (price, unit, limits) and a choice. Never a region.
- No text in the console mentions the provider.

## Acceptance

- A1. An operator creates an offer; it appears in `GET /platform/offers` and the provider catalogue holds one product and one price for it.
- A2. Changing title or description updates the provider product; changing the price archives the old provider price and creates a new one.
- A3. Deleting an unused offer archives its provider price and product and removes the row.
- A4. Deleting an offer with an open subscription answers 409 with the count; the provider is not called.
- A5. A provider failure on create, update or delete answers 502 and leaves our rows unchanged.
- A6. A user without `OperateFleet` gets 403 on create, update and delete.
- A7. An offer with `limits.deployments = 1`: an organisation creating its first deployment on it succeeds, its second is refused with the organisation-limit error.
- A8. An offer with `mcp_servers = 2` refuses a third MCP server on a deployment on it; an organisation override of 5 allows it.
- A9. With three deployments on two offers in one month, the organisation gets one statement with three lines and one provider invoice.
- A10. `GET /offers` returns only selectable offers and none of the legacy five.
- A11. Existing deployments on the legacy offers keep their quotas and subscriptions unchanged by the migration.
- A12. The console dialog shows no comparison table with one selectable offer and shows one with two.
- A13. `rg -i stripe` over `console/src` and over the API's `handlers`, `openapi.json` and domain returns nothing.
- A14. `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, and the console typecheck, lint and tests pass.

## Workstreams

1. API domain and storage: migration, offer entity and rules, `PaymentCatalogue` port, repositories, enforcement.
2. Provider adapter: the catalogue calls in the provider crate, with mocked HTTP tests like the existing ones.
3. API HTTP: handlers, routes, openapi.
4. Console: the Offers page, the API hooks, the dialog.

Order: 1, then 2 and 3 in parallel, then 4 (it needs the generated client).

## Out of scope

Repricing existing subscribers, enforcing `users`, size and hosting per offer, usage-based units, taxes, several currencies, a public pricing page.
