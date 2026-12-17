# Platform capacity per provider and region

Spec id: `capacity`. Acceptance tags are `@spec-capacity-<n>`.

## Goal

Platform staff set, for each cloud provider and region, whether Autharie builds clusters there and how many it may run at once. A full or closed location shows as out of stock before a customer creates a deployment, instead of failing during the build.

## Context

- Built offers (Dev, Starter) list every `Provider::ALL` × platform region as in stock (`offers/stock.rs`, `locations`). The regions come from `AUTHARIE_PLATFORM_REGIONS` plus the default region (`autharie-api/src/args.rs`, `regions_with`), with no provider attached.
- The only build limit is the fleet cap: `admit_in_fleet` sums the `max_nodes` of every built plane under an advisory lock (`nodes_in_use`) and answers 409 `E_FLEET_CAP_REACHED` at creation. The console cannot see it beforehand.
- A provider quota surfaces only as a failed build (`ProvisionError::QuotaExceeded`). Scaleway allows 20 Kapsule clusters in nl-ams on our project today.

Decisions taken on 2026-12-17:

- The quota counts built clusters per provider and region, every blueprint together (Dev, Starter, Launch). One number per location.
- Staff edit locations in the backoffice: a table and `/platform` endpoints, no redeploy. The console screen is a later change in the console repository.

## Glossary

| Term | Definition | Rejected synonym |
| --- | --- | --- |
| location | A provider and one of its regions, e.g. `scaleway/nl-ams`. | zone (a provider's subdivision of a region) |
| cluster cap | The most built clusters a location may hold at once. None means no cap. | quota (the provider's own limit) |
| cluster in use | A built plane of the location that is provisioning or still holds unreleased inventory, as the fleet cap counts it. | |

## Invariants

- A built deployment is placed only in an open location with room. Counting and placing happen under the fleet cap's advisory lock, so two creations cannot both take the last place.
- Closing a location or lowering its cap never touches clusters already built: it only stops new ones.
- The fleet cap stays and applies on top.

## Changes

Migration `platform_locations`:

- Table `platform_locations (provider TEXT, region TEXT, open BOOLEAN NOT NULL DEFAULT true, max_clusters INTEGER NULL CHECK (max_clusters >= 0), updated_at TIMESTAMPTZ, PRIMARY KEY (provider, region))`, `provider` checked like `data_planes.provider`.
- Seeded with `scaleway` × `fr-par`, `nl-ams`, `pl-waw`, `it-mil`, open, no cap. Production then sets `nl-ams` to 20.

Domain (`dataplane` or `offers`):

- `PlatformLocation { provider, region, open, max_clusters: Option<u32> }` and `LocationUse { location, clusters_in_use }`, with `has_room()`.
- Port `PlatformLocationRepository`: `list`, `get`, `upsert`, `delete`, `clusters_in_use(provider, region)` (same filter as `nodes_in_use`, counted per location).
- The platform regions come from this table instead of `AUTHARIE_PLATFORM_REGIONS`. `AUTHARIE_PLATFORM_DEFAULT_REGION` stays: a creation that names no location uses `scaleway` and that region.

Stock (`offers/stock.rs`):

- A built offer lists one location per open row of a provider that can build its blueprint, with `has_room` from the cap. A closed row is not listed. The tier is in stock when one location has room.

Placement (`deployments/service.rs`, `place_on_exclusive`):

- Unknown or closed location: 422 `RegionNotBuildable` (existing).
- Full location: 409 `E_OFFER_OUT_OF_STOCK` (existing `OfferOutOfStock`), checked under the fleet lock before the fleet cap.
- A Launch build by staff (`POST /platform/dataplanes`) is refused with 409 when its location is full.

Backoffice (`handlers/platform`), platform admin right, audited:

- `GET /platform/locations`: every row with `clusters_in_use`.
- `PUT /platform/locations/{provider}/{region}`: `{ open, max_clusters }`, creates or replaces. A cap below `clusters_in_use` is accepted: the location is then full.
- `DELETE /platform/locations/{provider}/{region}`: 409 while it has clusters in use.

`make openapi`.

## Out of scope

- The console screen for locations.
- Caps per offer, per node or per organisation.
- Reading the provider's own quotas through its API.

## Acceptance

- `@spec-capacity-1` Scenario: `scaleway/nl-ams` has a cap of 2 and 2 clusters in use. Then the Dev offer lists `nl-ams` with `has_room: false` and creating a Dev deployment there answers 409 `E_OFFER_OUT_OF_STOCK`.
- `@spec-capacity-2` Scenario: a closed location. Then no built offer lists it and a creation there answers 422 `RegionNotBuildable`.
- `@spec-capacity-3` Scenario: a location with no cap. Then it always has room; only the fleet cap can refuse.
- `@spec-capacity-4` Scenario: a released plane (inventory released) no longer counts; a plane still provisioning does.
- `@spec-capacity-5` Scenario (Postgres): two concurrent creations for the last place. Then exactly one is placed.
- `@spec-capacity-6` Scenario: `PUT /platform/locations/scaleway/nl-ams` with `max_clusters: 20` by a platform admin. Then it is stored, audited, and `GET` shows it with `clusters_in_use`; a caller without the platform right gets 403.
- `@spec-capacity-7` Scenario: `DELETE` on a location with a cluster in use answers 409; on an empty one it removes the row.
- `@spec-capacity-8` Scenario: every built-offer location is closed or full. Then the tier is out of stock in `GET /organisations/{id}/billing/offers`.
- `@spec-capacity-9` Scenario: a full location refuses `POST /platform/dataplanes` for a Launch build with 409.

## Risks

| Item | Owner |
| --- | --- |
| Production relies on `platformClusters.regions` today (infra `envs/production/autharie/values.yaml`: `nl-ams`, `pl-waw`, `it-mil`, plus the default `fr-par`, checked 2026-12-17). The seed covers the same four. Remove the infra value after deploy. | Nathael |

## Verify (exit)

```
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
make test-integration
cargo sqlx prepare --workspace -- --all-targets
make openapi
```
