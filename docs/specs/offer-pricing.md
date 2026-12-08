# Offer pricing: tax basis and billing unit

Status: draft, local. Never committed (docs/ stays untracked).

## Intent

When an offer is created, the operator chooses:

1. whether the price is entered excluding tax (HT) or including tax (TTC);
2. the billing unit the price is counted on: per hour, day, week, month or year.

The console always shows what the customer pays, tax included (TTC).
Stripe must carry the right unit so that its own reading of the offer is correct.

## Model

- `PriceBasis`: `including_tax` | `excluding_tax`. Default `including_tax`.
- `BillingUnit`: `per_deployment_hour` | `_day` | `_week` | `_month` | `_year`.
  Default `per_deployment_month` (today's only value).
- The VAT rate is configuration (`BILLING_VAT_PERCENT`, default 20). It is read when an
  offer is written and stored with it (`vat_rate_bp`), so changing the rate later never
  changes an existing offer or subscription.
- A `Tier` keeps:
  - `entered_price`: what the operator typed, in the chosen basis;
  - `unit_price`: the price per unit, tax included. It is what is charged;
  - `monthly_price`: the monthly equivalent of `unit_price`, for figures that need one
    month (the existing field, so nothing that reads it changes).
- Fixed once the offer exists: the unit and the basis. A price change recomputes
  `unit_price` and `monthly_price` with the stored rate.

## Rating

- A subscription's terms carry `unit` and `unit_price`.
- Amount of a line = `unit_price` x covered seconds / seconds of one unit.
  Seconds of a unit: hour 3600, day 86400, week 604800, year 31 557 600,
  month = the seconds of the billed calendar month (today's behaviour, unchanged).
- The monthly equivalent uses an average month of 2 629 800 seconds.
- Legacy offers and existing subscriptions are per month, `unit_price = monthly_price`.

## Stripe

- Catalogue price: `unit_amount` = the entered price, `tax_behavior` = the basis,
  `recurring[interval]` = hour is not an interval Stripe has, so an hourly offer is a
  one-time price carrying `metadata[unit]`; day, week, month and year map to the
  matching interval. The product gets `unit_label` and `metadata[unit]`.
- Invoice lines of the month-end invoice: `unit_amount` = the rated amount (tax
  included), `tax_behavior` = `inclusive`, and the description names the unit and the
  time covered.

## API (offers)

- Create: adds `price_basis` (optional, default `including_tax`); `unit` already exists.
- Update: price only. Basis and unit are refused.
- View: `price_minor` (entered), `price_basis`, `unit`,
  `price_including_tax_minor` (per unit), `monthly_price_including_tax_minor`.
- `GET /offers` (selectable) carries the same fields.

## Console

- Offer sheet: a price field with an HT/TTC choice, and a unit choice.
- Everywhere a price shows, it is the tax-included price with its unit, labelled TTC.

## Acceptance

- A1. An offer created excluding tax at 10.00 with a 20 % rate charges 12.00 per unit.
- A2. An offer created including tax at 12.00 charges 12.00 per unit.
- A3. An hourly offer at 0.10 invoices 200 hours as 20.00.
- A4. A monthly offer rates exactly as before (existing tests unchanged).
- A5. The unit and the basis of an existing offer cannot be changed.
- A6. Stripe receives the unit and the tax behaviour of the offer.
- A7. Existing offers and subscriptions keep their amounts.
