# Launch and Starter offers

Spec id: `offers`. Acceptance tags are `@spec-offers-<n>`.

## Goal

An operator builds a shared Launch cluster from the backoffice, a customer creates a Starter deployment that gets a cluster of its own, and each offer is open only to the organisations whose feature flag says so.

## Context

The commercial offers are Freemium, Launch, Starter, Business and Enterprise (offer document of 2026-12-11). Freemium runs today as `Offer::Free` (ADR 0006). This spec adds Launch and Starter. Business, Enterprise, MAU billing and the Launch to Starter migration are later specs.

What exists and is reused:

- `Tier` (`billing/tier.rs`): the catalogue row a customer subscribes to, with price, visibility and the shared data planes it runs on. Edited through `/platform/offers`.
- `Feature` flags (`docs/feature-flags.md`): a default plus an override per organisation, edited through `/platform/features` and `/platform/organisations/{id}/features`.
- The customer cloud build path (ADR 0002, 0004): a lease-based worker claims `data_planes` rows in `provisioning`, `ScalewayProvisioner` builds a Kapsule cluster and records each resource in `cluster_inventory`, `HelmBootstrapper` installs the data plane chart, and the first heartbeat makes the plane `active`.

What blocks the offers today:

- Any member can pick any `available` tier. The organisation offer overrides apply to the `Offer` enum on the path without a tier, and `place_as` skips that gate once a tier is chosen.
- A platform data plane is only registered (`POST /dataplanes`), then installed by hand. `ProvisionTarget::Platform` is refused by `LocalClusterProvisioner` and by `ScalewayProvisioner`.
- A dedicated data plane belongs to an organisation (`DataPlaneAllocation::Dedicated`), not to a deployment.

Decisions: ADR 0017 (native adapter builds platform clusters), ADR 0018 (one cluster per deployment), ADR 0019 (an offer is an `Offer` variant opened by a flag).

## Glossary

| Term | Definition | Rejected synonym |
| --- | --- | --- |
| offer | A variant of `Offer`: what a deployment runs on (size, shared or dedicated, database placement). | plan, tier |
| tier | A catalogue row: an offer with a price, a visibility and data planes. | offer (in the console the tier is shown as "offer") |
| offer flag | The `Feature` that opens one offer to an organisation. | entitlement |
| retired offer | An offer no new tier may point at. Deployments already on it keep running. | legacy offer |
| blueprint | The cluster the platform builds for an offer: `launch` or `starter`. | profile (`ClusterProfile` stays the customer cloud term) |
| built plane | A data plane whose cluster the platform created, as opposed to a registered plane. | provisioned plane |
| exclusive plane | A built plane that hosts exactly one deployment and is deleted with it. | dedicated plane (`Dedicated` stays the per-organisation allocation) |

## Invariants

- A deployment on an offer that has a flag is created only if the flag is enabled for its organisation. [test]
- An offer that has a flag is reachable only through a catalogue tier, never through the path without a tier. [type: `OfferAccess::Flag` has no plan list]
- Turning a flag off changes nothing for deployments that exist: they run, resize, back up and restore. [test]
- No new tier points at a retired offer. [constructor: `NewOffer::into_tier`]
- A tier whose offer has a blueprint names no data plane. A tier whose offer is shared and not retired names at least one. [constructor: `Tier::available_with_a_data_plane` and its replacement]
- An exclusive plane cannot exist without its organisation, its deployment and its blueprint. [type: `DataPlaneAllocation::Exclusive` fields, plus the `data_planes_owner_by_mode` CHECK]
- An exclusive plane hosts one deployment: placement never selects it for another. [test on `find_available` and on `place_as`]
- A registered plane (no blueprint) is never claimed by the worker. [test against Postgres]
- The request that creates a Starter deployment never calls the provider. The worker does. [test: the provisioner mock expects no call]
- The platform's provider credential is read from the control plane configuration and is never stored in the database or sent in a request. [type: `ProvisionTarget::Platform` carries no credential]
- `Offer::cheapest_with_mode` never returns an offer that has a flag or a blueprint. [test]

## Out of scope

- MAU metering, overage and capacity ceilings. Launch and Starter are billed at their flat monthly price.
- Business and Enterprise: load balancer, multi-AZ pools, KEDA, `Offer` variants.
- Moving a deployment from Launch to Starter. `resize_to` keeps refusing a change of data plane mode.
- Launch hardening: `ResourceQuota`, `LimitRange`, egress `NetworkPolicy` per namespace.
- Starter ingress through NAT rule 443 and `hostPort`, and the NAT failover controller. Starter ingress is the chart's `LoadBalancer` service.
- Automatic creation of the next Launch cluster when one is full.
- Decommissioning a healthy built shared plane. A built shared plane that ended `failed` is torn down by the worker; removing a Launch cluster that served customers is a later spec.
- PITR, cert-manager DNS-01, restricting each cluster's API server to the hub egress IP.
- OpenTofu, Argo CD and Kargo for these clusters (ADR 0017).
- Retiring `Plan`. It keeps driving member and deployment quotas and rollout targeting.
- A region choice for built planes. They are built in `args.dataplane.default_region`.
- Console changes (github.com/autharie/console).

## Design

### Domain

`offers`:

- `Offer` gains `Launch` and `Starter`. `Offer::ALL` stays ordered cheapest first: `Free, Launch, Sandbox, Standard, Scale, Starter, Private`.
- `Offer::access()` returns `OfferAccess::Plan(&[Plan])` for `Free` and the four retired offers, and `OfferAccess::Flag(Feature)` for `Launch` and `Starter`. `open_to`, `is_open_to`, `cheapest_tier`, `Plan::offers` and `offers_for` apply to plan offers only.
- `Offer::is_retired()` is true for `Sandbox`, `Standard`, `Scale`, `Private`.
- `Offer::blueprint()` is `Some(ClusterBlueprint::Starter)` for `Starter`, `None` otherwise. `Launch` has no blueprint of its own: its deployments are placed on shared planes built from `ClusterBlueprint::Launch`.
- `Offer::topology()`: `Starter` is `Topology::HIGH_AVAILABILITY`, every other offer is `Topology::SINGLE`. `subscribed_to` copies it onto the command.
- `Offer::mode()`: `Launch` is `Shared`, `Starter` is `Dedicated`. `Offer::database()`: both `Managed`.
- `Offer::resources()`, provisional until the footprint test: `Launch` 250m / 512 MiB / 5 GiB, `Starter` 1000m / 2048 MiB / 10 GiB.
- `quotas::default_quota`: `Launch` takes the `Sandbox` arm (3 MCP servers, 20 policies, 25 webhooks), `Starter` takes the `Standard` arm.

`features`:

- `Feature::OfferLaunch` (`offer_launch`) and `Feature::OfferStarter` (`offer_starter`), both off by default.
- `offers::require_open(features, organisation_id, offer)`: `Ok` for a plan offer, `features::service::require_enabled` for a flag offer.

`billing`:

- `SubscriptionLifecycle::choose`: a requested offer with `OfferAccess::Flag` and no catalogue tier is `BillingError::TierRequired`.
- `Tier::is_valid`: `legacy`, or the offer has a blueprint and `data_planes` is empty, or `data_planes` is not empty.
- `OfferAdminService`: refuses a retired `profile` on create, refuses data planes on a tier whose offer has a blueprint.
- Tier listings: `GET /offers` keeps a tier only if its offer is a plan offer or its flag default is on. `GET /organisations/{id}/billing/tiers` keeps a tier only if `require_open` passes for that organisation. `GET /organisations/{id}/billing/offers` returns those same tiers in the body of `GET /offers` (price with tax, limits, profile): it is what a console lists when a deployment is created.

`dataplane`:

- `ClusterBlueprint { Launch, Starter }`.
- `DataPlaneAllocation::Exclusive { organisation_id, deployment_id }`. `mode()` is `Dedicated`, `receives_platform_certificate()` is true, `owner()` is the organisation.
- `DataPlane` gains `blueprint: Option<ClusterBlueprint>` and `egress_address: Option<IpAddr>`. `DataPlane::to_build(allocation, region, capacity, blueprint)` is the only constructor that sets a blueprint.
- `ProvisionedCluster` gains `egress_address: Option<IpAddr>`.
- `DataPlaneService::build_dataplane(identity, BuildDataplaneCommand)`: requires `PlatformRight::OperateFleet`, refuses with `CoreError::ProvisioningUnavailable` when platform builds are not configured, refuses a blueprint other than `Launch` with `CoreError::BlueprintNotShared`, saves a `Shared` plane in `Provisioning` with `blueprint = Launch`, a placeholder capacity and the requested `max_deployments`, records `FleetAuditAction::DataPlaneBuildRequested`. `DataPlane::provisioned` keeps the plane's `max_deployments` when the built cluster reports none.

`deployments`:

- `place_as` gains a branch before `place_on_dedicated`: an offer with a blueprint and `Distribution::Shared` goes to `place_on_exclusive`, which saves `DataPlane::to_build(Exclusive { .. }, region, minimum_capacity, blueprint)` and returns. No lookup, no provisioner call. A failed insert of the deployment marks the plane `Failed`, as `abandon_unrecorded` does for customer cloud.
- `Provisioning::of` is returned for a deployment on an exclusive plane, as it is for customer cloud.
- The deployment detail exposes `provisioning` and `egress_address` when its plane was built for it alone (exclusive or customer cloud). `egress_address` is omitted while the plane has none.

### Application

- `AutharieService::create_deployment` and `change_subscription` call `offers::require_open` with the tier's offer, after `lifecycle.choose` or `lifecycle.change` resolved the tier and before anything is written. The recovery path does not call it.
- `customer_clusters` becomes `clusters`: `CustomerClusterQueue` is `ClusterQueue`, `CustomerClusterWorker` is `ClusterWorker`, `ClaimedCluster` carries a `ProvisionTarget`. The worker's steps are unchanged. Teardown also covers exclusive planes of deleted deployments and built shared planes that ended `failed`.
- The worker starts when customer cloud is active or platform builds are active. A claimed plane whose target is not active is failed with a readable reason.
- A deployment on an exclusive plane gets the default `BackupSchedule` and the archive section of the payload, as on a shared plane.
- When an exclusive plane ends `failed` (a claim that cannot be resolved, `queue.fail` or `fail_silent`), the queue closes its deployment's open subscription at that instant through `SubscriptionLifecycle::close_open`, in the transaction that fails the plane. The time between creation and the failure stays billed, prorated. A customer cloud plane that fails keeps today's behaviour.
- Starter ingress is the `LoadBalancer` service the data plane chart already creates. The adapter creates no ingress resource.

### Ports

- `ClusterProvisioner` (`dataplane/provisioner.rs`): unchanged trait, generic dispatch as today. `ProvisionRequest` and `ProvisionTarget` change as frozen below.
- `ClusterQueue` (`autharie-core/src/application/clusters/ports.rs`): generic dispatch as today.
- `ClusterInventory`: unchanged trait. `ResourceKind` gains `PublicGateway`, `GatewayIp`, `GatewayNetwork`.

### Adapters

- `ScalewayProvisioner`: accepts `ProvisionTarget::Platform`. It opens a session from `PlatformAccount` (access key, secret key, project id) held in its configuration. Shapes, overridable by arguments:

  | Blueprint | Node type | Nodes | Autoscaling | Control plane |
  | --- | --- | --- | --- | --- |
  | `launch` | `DEV1-M` | min 3, max 10 | yes | mutualized |
  | `starter` | `DEV1-M` | 2 | no | mutualized |

  Build order, each id recorded before the next call: private network, gateway IP, public gateway, gateway network (default route pushed to the private network), cluster, pool with `public_ip_disabled: true`. Teardown is the reverse. The gateway IP is returned as `egress_address`. Capacity is the node size times the maximum node count; for `launch` the requested `max_deployments` is kept.
- `PostgresClusterClaims`: claims `mode IN ('customer', 'exclusive')` joined to a live deployment, plus `mode = 'shared' AND blueprint IS NOT NULL`. Same lease predicate, same `FOR UPDATE SKIP LOCKED`.
- `LocalClusterProvisioner` is deleted. `place_on_dedicated` answers `ProvisioningUnavailable` itself when the organisation has no registered dedicated plane, and `DeploymentServiceImpl` no longer takes a provisioner.
- HTTP: `POST /platform/dataplanes` with `{ "blueprint": "launch", "region": "fr-par", "max_deployments": 50 }` answers `202` with the data plane. `blueprint` other than `launch` is `422`. The existing `GET /dataplanes` and `GET /dataplanes/{id}` return `blueprint` and `egress_address`.
- Arguments: `--platform-clusters-enabled`, `AUTHARIE_PLATFORM_SCALEWAY_ACCESS_KEY`, `AUTHARIE_PLATFORM_SCALEWAY_SECRET_KEY`, `AUTHARIE_PLATFORM_SCALEWAY_PROJECT_ID`, and node type and node counts per blueprint. `platform_clusters_active()` mirrors `customer_cloud_active()`.

### Migrations (`libs/autharie-core/migrations`)

- `data_planes`: add `blueprint TEXT CHECK (blueprint IN ('launch', 'starter'))` and `egress_address TEXT` (sqlx is built without its `ipnetwork` feature, so the repository parses the address). `mode` accepts `'exclusive'`. `data_planes_owner_by_mode` requires, for `exclusive`, `organisation_id`, `deployment_id` and `blueprint` set and `credential_id` null.
- `billing_tiers.offer` CHECK accepts `'launch'` and `'starter'`.
- No data migration. No row changes offer.

### Errors

- `CoreError::FeatureNotEnabled` (existing, `403 E_FEATURE_NOT_ENABLED`) for a closed offer flag.
- `BillingError::TierRequired` (existing) for a flag offer asked without a tier.
- `BillingError::RetiredOffer { offer }` (new) for a tier created on a retired offer.
- `BillingError::DedicatedOfferNamesDataPlanes { code }` (new).
- `CoreError::ProvisioningUnavailable` (existing) when platform builds are not configured.
- `ProvisionError` (existing variants) as the failure reason of a built plane.

## Acceptance (Gherkin)

Offer flags:

- `@spec-offers-1` Scenario: an organisation without `offer_starter` asks for a deployment on a tier whose offer is `starter`. Then the answer is `403 E_FEATURE_NOT_ENABLED` naming `offer_starter`, and no data plane, deployment or subscription row exists.
- `@spec-offers-2` Scenario: the operator sets the `offer_starter` override to `true` for that organisation. Then the same request is accepted.
- `@spec-offers-3` Scenario: `GET /organisations/{id}/billing/tiers` omits the Starter tier while the flag is off for the organisation and lists it once it is on.
- `@spec-offers-4` Scenario: `GET /offers` omits every tier whose offer flag default is off, and lists it once the default is on.
- `@spec-offers-5` Scenario: an organisation without `offer_launch` changes a deployment's subscription to the Launch tier. Then the answer is `403 E_FEATURE_NOT_ENABLED` and the subscription is unchanged.
- `@spec-offers-6` Scenario: the flag is turned off after a Launch deployment exists. Then the deployment keeps its status, and restoring one of its backups places a new deployment.
- `@spec-offers-7` Scenario: an operator creates a tier with profile `standard`. Then the answer is a refusal naming the retired offer, and no Stripe product is created.
- `@spec-offers-8` Scenario: a request names offer `starter` with no tier. Then the answer is `TierRequired`.
- `@spec-offers-9` Scenario: an operator creates an available tier with profile `starter` and no data plane. Then it is selectable. With a data plane in the body it is refused.
- `@spec-offers-28` Scenario: `GET /organisations/{id}/billing/offers` omits the Starter offer while `offer_starter` is off for the organisation and lists it, with its profile, price and limits, once it is on.

Launch:

- `@spec-offers-10` Scenario: an operator posts `{ blueprint: launch, region, max_deployments: 50 }` to `/platform/dataplanes`. Then the answer is `202`, the plane is `shared`, `provisioning`, with blueprint `launch`, and the fleet audit trail has `dataplane.build_requested`. Without `OperateFleet` the answer is `403`.
- `@spec-offers-11` Scenario: platform builds are not configured. Then the same request is refused with `ProvisioningUnavailable` and no row exists.
- `@spec-offers-12` Scenario: the worker claims that plane. Then the provisioner is called with `ProvisionTarget::Platform { blueprint: Launch }`, the plane gets its Herald binding and its capacity with `max_deployments = 50`, and its first heartbeat makes it `active`.
- `@spec-offers-13` Scenario: a shared plane registered through `POST /dataplanes` sits in `provisioning`. Then the worker never claims it.
- `@spec-offers-14` Scenario: the build fails at the node pool. Then the plane is `failed` with the `ProvisionError` text and every recorded resource is released.
- `@spec-offers-15` Scenario: the built plane is attached to the Launch tier and a flagged organisation with a valid payment method creates a deployment on that tier. Then the deployment is placed on that plane with the Launch resources, a managed database and one replica.
- `@spec-offers-16` Scenario: the plane holds `max_deployments` deployments. Then the next Launch deployment is refused with `NoDataPlaneAvailable`.

Starter:

- `@spec-offers-17` Scenario: a flagged organisation with a valid payment method creates a deployment on the Starter tier. Then the answer is `201`, the deployment is `pending`, a new plane is `exclusive` for that organisation and deployment with blueprint `starter` in `provisioning`, the deployment's `provisioning.step` is `creating_infrastructure`, and the provisioner was not called by the request.
- `@spec-offers-18` Scenario: the same organisation creates a second Starter deployment. Then a second plane exists.
- `@spec-offers-19` Scenario: another deployment of the same organisation is placed while an exclusive plane has room. Then it is not placed on the exclusive plane.
- `@spec-offers-20` Scenario: the worker builds the Starter plane against the Scaleway fake. Then the calls create a private network, a gateway IP, a public gateway attached to the network, a cluster and a pool of 2 `DEV1-M` nodes with `public_ip_disabled`, in that order, and the plane's `egress_address` is the gateway IP.
- `@spec-offers-21` Scenario: the plane's Herald sends its first heartbeat and claims the `deployment.create` action. Then the payload has `replicas: 2`, `database_instances: 2`, `storage_gib: 10`, and the deployment detail returns the `egress_address`.
- `@spec-offers-22` Scenario: the build fails. Then the plane is `failed`, the deployment's `provisioning.status` is `failed` with the reason, and every recorded resource is released.
- `@spec-offers-23` Scenario: the Starter deployment is deleted. Then the worker tears the cluster down in reverse order, the inventory has no unreleased resource and the plane is `disabled`.
- `@spec-offers-24` Scenario: the organisation has no valid payment method. Then the Starter request is refused by the existing billing error and no data plane row exists.
- `@spec-offers-25` Scenario: a Launch deployment's subscription is changed to the Starter tier. Then it is refused with `DataPlaneModeChange`.
- `@spec-offers-26` Scenario: the build of a Starter plane fails one hour after the deployment was created. Then the deployment's subscription ends at the failure instant, and the statement of the month has one line for that deployment covering that hour.
- `@spec-offers-27` Scenario: a Starter plane never sends a heartbeat and the worker fails it as silent. Then the deployment's subscription ends at that instant.

## Simulation

No. The concurrency is the existing lease and `SKIP LOCKED` claim of ADR 0004. The new claim predicate and the new teardown predicate are covered by the Postgres integration tests in `libs/autharie-postgres/tests/cluster_claims.rs`.

## Workstreams

| Name | Mission | Depends on | Owned files |
| --- | --- | --- | --- |
| W1 offer-model | `Offer::Launch`, `Offer::Starter`, `OfferAccess`, retired offers, `topology`, `blueprint`, quota defaults, tier validity, the `billing_tiers.offer` migration | frozen contracts | `autharie-domain/src/offers/`, `quotas/mod.rs`, `billing/tier.rs`, `billing/offers_admin.rs`, `billing/lifecycle.rs` |
| W2 offer-flags | `Feature` variants, `offers::require_open`, the gate in create and change, both tier listings, `docs/feature-flags.md` | W1 | `autharie-domain/src/features/mod.rs`, `autharie-core/src/application/deployment/mod.rs`, `application/billing/mod.rs`, `autharie-api/src/handlers/billing/` |
| W3 cluster-queue | `Exclusive` allocation, `blueprint` and `egress_address` on the plane, the `data_planes` migration, the rename to `clusters`, claim and teardown queries, `ProvisionTarget::Platform { blueprint }` | frozen contracts | `autharie-domain/src/dataplane/`, `autharie-core/src/application/customer_clusters/` (moved), `autharie-core/src/infrastructure/pooled/queue.rs`, `autharie-postgres/src/dataplane/` |
| W4 scaleway-platform | `PlatformAccount`, blueprint shapes, public gateway, private nodes, new inventory kinds, the arguments | W3 | `autharie-scaleway/src/`, `autharie-api/src/args.rs`, `apps/control-plane/src/customer_cloud.rs`, `charts/autharie-control-plane/` |
| W5 launch-build | `build_dataplane`, `POST /platform/dataplanes`, the audit action, `openapi.json` | W3 | `autharie-domain/src/dataplane/service.rs`, `autharie-api/src/handlers/platform/` |
| W6 starter-placement | `place_on_exclusive`, the provisioning view, `egress_address` in the deployment detail, the backup schedule, closing the subscription of a failed build, the e2e scenario | W1, W3 | `autharie-domain/src/deployments/service.rs`, `deployments/provisioning.rs`, `autharie-core/src/application/deployment/mod.rs`, `autharie-e2e/` |

W1 and W3 are serialised: both write `autharie-domain`, and one checkout cannot compile two half-done changes to the same crate. W2, W4, W5 and W6 follow.

Status:

| Workstream | Status |
| --- | --- |
| W1 offer-model | integrated 2026-12-11 |
| W3 cluster-queue | integrated 2026-12-11 |
| W2 offer-flags | integrated 2026-12-12 |
| W4 scaleway-platform | integrated 2026-12-12 |
| W5 launch-build | integrated 2026-12-12 |
| W6 starter-placement | integrated 2026-12-12 |

Orchestrator-owned files: `autharie-domain/src/lib.rs`, `billing/mod.rs` (error enums), `autharie-api/src/errors.rs`, `features/mod.rs`, `dataplane/blueprint.rs`, `autharie-core/migrations/`.

Regenerated at integration: `.sqlx/` with `cargo sqlx prepare --workspace -- --all-targets`, `openapi.json` with `make openapi`.

Decision log:

- `CoreError::OfferOpenedByFlag` refuses an organisation offer override on a flag offer. Rejected: accepting an override nothing reads.
- The synchronous provision in `place_on_dedicated` is removed with its provisioner parameter. Rejected: an optional blueprint on `ProvisionTarget::Platform` to keep a call that always failed.
- A claimed plane with an impossible shape (exclusive or built shared without a blueprint, dedicated) is failed with a reason by the queue.
- `fail_silent` covers exclusive and built shared planes without joining the deployment, as it does for customer planes.

## Frozen contracts

```rust
pub enum Offer { Free, Launch, Sandbox, Standard, Scale, Starter, Private }

pub enum OfferAccess {
    Plan(&'static [Plan]),
    Flag(Feature),
}

impl Offer {
    pub fn access(self) -> OfferAccess;
    pub fn is_retired(self) -> bool;
    pub fn blueprint(self) -> Option<ClusterBlueprint>;
    pub fn topology(self) -> Topology;
}

pub async fn require_open<F: FeatureRepository>(
    features: &F,
    organisation_id: OrganisationId,
    offer: Offer,
) -> Result<(), CoreError>;

pub enum Feature { CustomerCloud, Agents, OfferLaunch, OfferStarter }

#[serde(rename_all = "snake_case")]
pub enum ClusterBlueprint { Launch, Starter }

pub enum DataPlaneAllocation {
    Shared,
    Dedicated { organisation_id: OrganisationId },
    Exclusive { organisation_id: OrganisationId, deployment_id: DeploymentId },
    Customer { organisation_id: OrganisationId, deployment_id: DeploymentId, credential_id: CloudCredentialId },
}

pub struct ProvisionRequest {
    pub data_plane_id: DataPlaneId,
    pub owner: Option<OrganisationId>,
    pub region: Region,
    pub minimum: DeploymentResources,
    pub target: ProvisionTarget,
}

pub enum ProvisionTarget {
    Platform { blueprint: ClusterBlueprint },
    Customer { credential_id: CloudCredentialId, profile: ClusterProfile, deployment_id: DeploymentId },
}

pub struct ProvisionedCluster {
    pub herald: HeraldBinding,
    pub capacity: Capacity,
    pub egress_address: Option<IpAddr>,
}

pub struct ClaimedCluster {
    pub data_plane: DataPlane,
    pub target: ProvisionTarget,
    pub resources: DeploymentResources,
}

pub struct BuildDataplaneCommand {
    pub blueprint: ClusterBlueprint,
    pub region: Region,
    pub max_deployments: u32,
}

pub enum ResourceKind { Cluster, NodePool, PrivateNetwork, PublicGateway, GatewayIp, GatewayNetwork }
```

Database values: `data_planes.mode = 'exclusive'`, `data_planes.blueprint IN ('launch', 'starter')`, feature keys `offer_launch` and `offer_starter`, offer names `launch` and `starter`.

## Risks / open questions

| Item | Owner |
| --- | --- |
| The Launch and Starter instance resources are provisional. The footprint test (RAM and CPU of one customer, idle and under k6) sets them. A deployment keeps the resources it was created with. | Nathael |
| Starter ingress is a Scaleway load balancer (decided 2026-12-11). Its price is not in the 54 € infrastructure cost of the offer document: update the Starter margin. | Nathael |
| Capacity of a `launch` plane counts every node up to the autoscaler maximum and reserves nothing for the data plane stack. The first tenants can fit on paper and not schedule. | W4 implementer |
| `Plan::Free` allows one deployment. A Free-plan organisation that holds a free deployment cannot add a Launch or Starter one unless the tier sets `limits.deployments`. The Launch and Starter tiers must set it. | Nathael, when creating the tiers |
| The platform's Scaleway API key sits in the control plane environment and can create and delete every customer cluster. Each cluster's API server stays reachable from the internet until the hub restriction lands. | Nathael |
| `offer_launch` must stay off by default until the Launch hardening spec (quotas and egress policy per namespace) is merged. Nothing in the code enforces this. | Nathael |
| Scaleway project quotas (clusters, gateways, IPs) bound how many Starter customers one project holds. A refusal surfaces as `ProvisionError::QuotaExceeded`. | Nathael |

## Verify (exit)

```
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo sqlx prepare --workspace -- --all-targets
make openapi
make test
REQUIRE_DATABASE_URL=1 make test-integration
```

Amended: 2026-12-11 a failed build closes the deployment's subscription (acceptance 26 and 27).
Amended: 2026-12-11 Starter ingress stays the chart's load balancer, decided rather than open.
Amended: 2026-12-12 decommissioning a healthy built shared plane is out of scope; only a failed one is torn down.
Amended: 2026-12-12 closing the subscription of a failed build applies to exclusive planes only and runs in the queue's transaction.
Amended: 2026-12-12 the catalogue of one organisation (`GET /organisations/{id}/billing/offers`, acceptance 28): `GET /offers` does not know the organisation, so an offer opened by an override was never listed to the console.
