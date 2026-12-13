# Placement by offer

Spec id: `oplace`. Acceptance tags are `@spec-oplace-<n>`.

## Goal

An operator creates an offer without choosing data planes. A customer picks an offer among those open to them, says how many users they expect, picks a provider and a region of that provider. A shared deployment goes to a data plane of that provider and region that serves its offer and has room. When none has room, the offer is out of stock: the catalogue says so and the creation is refused. A Starter deployment keeps getting a cluster built on request.

## Context

- A tier names its data planes (`billing_tier_data_planes`, `Tier::data_planes`). `subscribed_to` copies them into `CreateDeploymentCommand::candidate_planes`, and `place_on_shared` searches only those, whatever the region (`deployments/service.rs:220`).
- A tier with no data plane falls back to every active shared plane in `command.region`. A deployment's region is not chosen by the customer: creation always passes `dataplane.default_region` (`create_deployment.rs:226`). In production that is `fr-par`, while the Launch plane is in `nl-ams`.
- With no candidates, nothing ties a plane to an offer: a Launch deployment can land on a freemium plane, and a free deployment on a Launch plane.
- A platform-built shared plane carries `blueprint = launch`. A plane registered by hand (`POST /dataplanes`) has no blueprint. A Starter plane is exclusive and built for one deployment (`place_on_exclusive`).
- A shared plane can be limited to a list of organisations (`data_plane_organisations`, spec `dataplane-allowed-organisations`).

Decisions taken on 2026-12-13:

- The offer a shared plane serves is derived from its blueprint. No new field.
- Out of stock is shown in the organisation's catalogue and refused at creation.
- `data_planes` is removed from tiers everywhere: API, console, domain and database.

## Glossary

| Term | Definition | Rejected synonym |
| --- | --- | --- |
| served offer | The offer a shared plane takes deployments for, derived from its blueprint. | plane offer, pool |
| out of stock | No active shared plane that serves the offer, is open to the organisation and has room for the offer's resources. | full, unavailable |

## Invariants

- A shared deployment is placed only on a plane whose blueprint is the offer's shared blueprint: `Launch` for `Offer::Launch`, none for every other shared offer. [SQL predicate, Postgres test]
- A tier holds no data plane. [type: the field is gone]
- A shared deployment created with a provider and a region is placed only on a plane of that provider and region. Created without them (a console that predates them), it is placed in any region. A restore keeps the region it names. [SQL predicate, domain test]
- A plane limited to other organisations never counts as stock for this one. [SQL predicate, Postgres test]
- Out of stock is answered the same way whether the planes are full, at their deployment limit, or closed to the organisation. [domain test]

## Out of scope

- Moving an existing deployment when its plane no longer serves its offer.
- Stock for dedicated offers (`Starter`, customer cloud, retired `Private`): always in stock here. Scaleway quotas still surface as a failed build.

## Design

### Domain

- `Offer::shared_blueprint() -> Option<ClusterBlueprint>`: `Some(Launch)` for `Launch`, `None` otherwise.
- `PlacementRequest`: `candidates` is replaced by `blueprint: Option<ClusterBlueprint>`. `region` stays `Option<Region>`.
- `CreateDeploymentCommand`: `candidate_planes` and `with_candidate_planes` are removed. `pinned_region: bool`, false by default, set by `pin_region()`. The restore path calls `pin_region()`.
- `place_on_shared(organisation_id, region, mode, resources, offer)`: asks `find_available` with `region` only when the command pinned it, and `blueprint = offer.shared_blueprint()`. On `None` it returns `CoreError::OfferOutOfStock { offer }`. A pinned region that no plane serves stays `UnknownRegion`.
- `Tier`: the `data_planes` field goes, with `available_with_a_data_plane` and the data plane half of `is_valid`. `NewOffer` and `OfferChanges` lose `data_planes`. `OfferAdminService` loses `check_data_planes` and `TierRepository::all_shared_data_planes`.
- A new tier defaults to `available`.
- `offers::in_stock(organisation_id, offer) -> bool`: `true` for an offer that is not shared or that has a blueprint of its own (`Starter`). Otherwise one `find_available` with `region: None`, the offer's `shared_blueprint`, its `resources()` and the heartbeat window.

### Adapters

- Postgres `find_available`: the `candidates` predicate becomes `AND (dp.mode <> 'shared' OR dp.blueprint IS NOT DISTINCT FROM $n)`. Both statements (with and without region).
- Migration `drop_offer_data_planes`: `DROP TABLE billing_tier_data_planes`. The down migration recreates it empty.
- `tier_repository.rs`: the reads and writes of `billing_tier_data_planes` go.

### API

- `CreateOfferRequest`, `UpdateOfferRequest` and the platform offer view lose `data_plane_ids`. The view also loses `valid`, which only reported the data plane rule. A request that still sends `data_plane_ids` is refused by `deny_unknown_fields` with `400`, as every malformed offer body already is.
- `GET /organisations/{id}/billing/offers`: each offer gains `in_stock: bool`.
- `POST /organisations/{id}/deployments` and the subscription change: `409 E_OFFER_OUT_OF_STOCK` naming the offer, from `CoreError::OfferOutOfStock`.
- `openapi.json` regenerated.

### Console (separate PR)

- The offer form loses its "Data planes" section, and the offer list loses its data plane column and anything that read `valid`.
- The deployment creation sheet shows an out of stock offer greyed out with "Out of stock", and cannot select it.
- `E_OFFER_OUT_OF_STOCK` is shown as "This offer is out of stock. Try again later or choose another offer."

## Errors

- `CoreError::OfferOutOfStock { offer }`: `409 E_OFFER_OUT_OF_STOCK`.
- `NoDataPlaneOpenToOrganisation` and `DataPlaneAtDeploymentLimit` are no longer returned by shared placement. They stay where other paths use them.

## Acceptance (Gherkin)

- `@spec-oplace-1` Scenario: an operator creates an offer with no data plane. Then the answer is `201`, the offer is `available`, and the stored tier has no data plane.
- `@spec-oplace-2` Scenario: a request to create or update an offer sends `data_plane_ids`. Then the answer is `400` naming the field.
- `@spec-oplace-3` Scenario: an active free plane without blueprint has room in `nl-ams`, the default region is `fr-par`, and a member creates a free deployment. Then it is placed on that plane.
- `@spec-oplace-4` Scenario: the only active plane with room has blueprint `launch`, and a member creates a free deployment. Then the answer is `409 E_OFFER_OUT_OF_STOCK`.
- `@spec-oplace-5` Scenario: a flagged organisation creates a Launch deployment, a free plane and a Launch plane both have room. Then it is placed on the Launch plane.
- `@spec-oplace-6` Scenario: the Launch plane is limited to another organisation. Then a Launch deployment is refused with `409 E_OFFER_OUT_OF_STOCK`.
- `@spec-oplace-7` Scenario: the Launch plane holds `max_deployments` deployments. Then a Launch deployment is refused with `409 E_OFFER_OUT_OF_STOCK`.
- `@spec-oplace-8` Scenario: `GET /organisations/{id}/billing/offers` while no Launch plane has room. Then the Launch offer has `in_stock: false` and the free offer, with a free plane that has room, has `in_stock: true`.
- `@spec-oplace-9` Scenario: a Starter offer and no plane at all. Then it has `in_stock: true`, and a creation builds an exclusive plane as before.
- `@spec-oplace-10` Scenario: a restore names region `fr-par` and the only free plane with room is in `nl-ams`. Then the restore is refused, and nothing is placed in `nl-ams`.
- `@spec-oplace-11` Scenario: the migration runs on a database where a tier names data planes. Then the table is gone and the tier is unchanged otherwise.
- `@spec-oplace-12` Scenario (console): the creation sheet lists an offer with `in_stock: false` greyed out with "Out of stock", and it cannot be selected.

## Amendment 2026-12-13: provider, region and number of users

Decisions taken on 2026-12-13, after the first version of this spec:

- The creation panel asks, in this order: the offer, the number of users, the provider (with its logo), the region of that provider.
- The number of users filters and recommends: an offer whose `limits.users` is below it is greyed out with "Up to N users", and the smallest offer that covers it is preselected. It changes neither the price nor the placement, and is not stored.
- The panel shows the providers the backend serves: Scaleway today.
- For a shared offer, only regions where a plane of the offer is open to the organisation are listed. A region whose planes have no room is greyed out with "Out of stock". For Starter, every region where the platform builds clusters for that provider is listed and in stock.

### Domain and adapters

- `data_planes.provider TEXT NOT NULL DEFAULT 'scaleway'`, CHECK on the values of `Provider`. `DataPlane` gains `provider: Provider`. Every plane that exists is Scaleway. `POST /dataplanes` accepts an optional `provider`, `scaleway` when absent. A platform build sets the provider of the adapter that builds it.
- `PlacementRequest` gains `provider: Option<Provider>`. `find_available` adds `AND ($n::text IS NULL OR dp.provider = $n)`.
- `CreateDeploymentCommand` gains `provider: Option<Provider>`. A creation that names a region pins it (`pin_region()`), and its provider must be named with it. A creation that names neither keeps the any-region placement.
- Starter: the exclusive plane is built in the requested region, which must be one where the platform builds for that provider, else `422 E_REGION_NOT_BUILDABLE`. Without a requested region it stays `dataplane.default_region`.
- `offers::locations(organisation_id, offer) -> Vec<OfferLocation { provider, region, in_stock }>`:
  - shared offer: one entry per (provider, region) that has an active plane serving the offer and open to the organisation; `in_stock` when one of them has room for the offer's resources;
  - Starter: one entry per region where the platform builds clusters, `in_stock: true`;
  - other dedicated offers: none.
- `in_stock` stays on the offer and is true when one location is in stock (Starter: always).

### API

- `CreateDeploymentRequest`: `region` is accepted again, with a new optional `provider`. Naming a region without a provider, or a provider without a region, is `422`. A region where the offer has no plane open to the organisation is `409 E_OFFER_OUT_OF_STOCK`, like a full one.
- `GET /organisations/{id}/billing/offers`: each offer gains `locations: [{ provider, region, in_stock }]`. `limits.users` is already there.
- `GET /providers`: the providers the installation serves, `[{ id: "scaleway", name: "Scaleway" }]`. The logo is a console asset keyed by `id`.

### Console (separate PR, after the backend is deployed)

- The creation sheet becomes four steps: offer (filtered by users), number of users, provider cards with the provider's SVG logo, region list of that provider from `locations`.
- The request sends `provider` and `region`.

### Acceptance

- `@spec-oplace-13` Scenario: a member creates a free deployment with provider `scaleway` and region `nl-ams`, and a free plane in `nl-ams` has room. Then it is placed there.
- `@spec-oplace-14` Scenario: the same with region `fr-par`, where the only free plane is full. Then the answer is `409 E_OFFER_OUT_OF_STOCK`, even though a free plane in `nl-ams` has room.
- `@spec-oplace-15` Scenario: a creation names a region and no provider. Then the answer is `422`.
- `@spec-oplace-16` Scenario: a creation names neither provider nor region. Then it is placed in any region, as in `@spec-oplace-3`.
- `@spec-oplace-17` Scenario: `GET /organisations/{id}/billing/offers` with a free plane in `nl-ams` that has room and a full one in `fr-par`. Then the free offer lists `scaleway/nl-ams` in stock and `scaleway/fr-par` out of stock, and no other region.
- `@spec-oplace-18` Scenario: a Launch plane limited to another organisation. Then its region is not in the Launch offer's locations for this organisation.
- `@spec-oplace-19` Scenario: a Starter deployment with region `pl-waw`. Then its exclusive plane is built in `pl-waw`. With a region where the platform does not build, the answer is `422 E_REGION_NOT_BUILDABLE`.
- `@spec-oplace-20` Scenario: the migration runs. Then every existing plane has provider `scaleway`.
- `@spec-oplace-21` Scenario (console): with 5000 users entered, an offer with `limits.users` 1000 is greyed out with "Up to 1000 users" and the smallest offer that covers 5000 is preselected.
- `@spec-oplace-22` Scenario (console): choosing Scaleway lists the regions of the chosen offer's locations, greys out those not in stock, and the request sends `provider` and `region`.

## Workstreams

| Workstream | Content | Files |
| --- | --- | --- |
| W1 backend | Domain, Postgres, migration, API, `openapi.json`, `.sqlx`, tests 1 to 11 | `autharie-domain/src/{offers,billing,deployments,dataplane}`, `autharie-postgres/src/{billing,dataplane}`, `autharie-core/migrations`, `autharie-core/src/application/{deployment,backup,billing}`, `autharie-api/src/handlers/{platform,billing,deployments}` |
| W2 console | Offer form, offer list, creation sheet, error text, test 12 | `console/src/domain/{offers,deployment}` |

## Risks / open questions

| Item | Owner |
| --- | --- |
| Every active shared plane without blueprint becomes free stock, whatever tier named it before. Check the fleet list before the deploy: a hand-registered plane that should not take free deployments must be drained or limited to organisations. | Nathael |
| Placement in any region means a free deployment can move to another country than before. Regions are not a product promise today (`CreateDeploymentRequest.region` is refused). | Nathael |
| `in_stock` is read before creation: a plane can fill in between, and the creation then answers `E_OFFER_OUT_OF_STOCK`. | accepted |

## Verify (exit)

```
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo sqlx prepare --workspace -- --all-targets
make openapi
make test
REQUIRE_DATABASE_URL=1 make test-integration
```
