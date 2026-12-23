# Platform cluster shape

Spec id: `shape`. Acceptance tags are `@spec-shape-<n>`.

## Goal

An operator chooses the node type, the node bounds and the volume of a cluster the platform builds, changes them after the build, and removes a Launch data plane that is no longer used. Limits set in the chart keep the spend of the platform account bounded while there are no paying customers.

## Context

ADR 0017 builds Launch and Starter clusters in Autharie's own Scaleway account. Today:

- The shape of every platform cluster comes from `platformClusters.launch` and `platformClusters.starter` in the chart (`ClusterShape` in `autharie-scaleway/src/config.rs`). All Launch clusters of an installation have the same shape, and the chart defaults are 3 to 10 `DEV1-M` nodes.
- `POST /platform/dataplanes` takes `blueprint`, `region` and `max_deployments` only.
- A built cluster cannot be changed. `ScalewayProvisioner::resize` exists for customer clusters and refuses the platform account and a node type change.
- The teardown worker releases a shared platform plane only when it is `failed` (`teardown_candidates`). A Launch plane that was `active` and then disabled keeps its cluster, and `DELETE /dataplanes/{id}` answers `409` forever.

Decisions taken on 2026-12-12:

- The allowed node types are a list in the chart.
- A shape can be changed after the build, the node type included.
- Launch and Starter clusters can both be changed from the backoffice.
- Chart limits: node types `DEV1-M` and `DEV1-L`, 1 to 3 nodes per cluster, 100 GiB of volume at most.
- One fleet cap: the platform clusters together have at most 6 nodes.
- The build and change forms show an estimated monthly cost.

## Glossary

| Term | Definition | Rejected synonym |
| --- | --- | --- |
| shape | The node type, the fewest and most nodes, and the volume budget of one platform cluster. | size, profile (`ClusterProfile` is the customer cloud term) |
| shape limits | What the chart allows a shape to be: node types, node bounds, volume. | quota |
| fleet cap | The most nodes all platform clusters may reach together. | budget |
| nodes in use | The sum of `max_nodes` over the platform clusters that cost money: in `provisioning`, or with unreleased resources in `cluster_inventory`. A pending shape counts with the larger of its `max_nodes` and the applied one. | |
| reshape | Applying a new shape to a built cluster. | resize (kept for customer clusters) |

## Invariants

- Every data plane with a blueprint has a shape. A data plane without a blueprint has none. [SQL CHECK]
- A shape has `1 <= min_nodes <= max_nodes` and `volume_gib >= 1`. [constructor: `ClusterShape::new`]
- A shape stored on a plane was within the shape limits when it was accepted. [`ShapeLimits::admit`, called by build, reshape and Starter placement]
- Nodes in use never exceed the fleet cap through a build, a reshape or a Starter placement. [`ShapeLimits::admit_in_fleet`, test]
- A plane has at most one pending shape. [domain: `DataPlane::request_reshape`]
- The chart defaults are within the chart limits, or the control plane does not start. [startup check, test]

## Out of scope

- The cost of the Public Gateway and of the load balancer. The estimate covers the nodes only and says so.
- A reshape of a customer cloud cluster (existing `resize`).
- Changing the region or the blueprint of a built plane.
- Draining a node with care before its pool is deleted. Kapsule cordons and drains on pool deletion, and a single-replica deployment is down while its pod moves.

## Changes

`dataplane` (domain):

- `ClusterShape { node_type: String, min_nodes: u32, max_nodes: u32, volume_gib: u32 }` moves from `autharie-scaleway` to `autharie-domain/src/dataplane/shape.rs`. Autoscaling is `min_nodes < max_nodes`, no longer a field.
- `ShapeLimits { node_types: Vec<String>, min_nodes: u32, max_nodes: u32, max_volume_gib: u32, fleet_max_nodes: u32 }`.
  - `admit(&shape)` refuses with `ShapeError::NodeTypeNotAllowed`, `NodeBounds` or `Volume`.
  - `admit_in_fleet(in_use, adding)` refuses with `ShapeError::FleetCapReached { cap, in_use, adding }`.
- `PlatformShapes { limits, launch: ClusterShape, starter: ClusterShape }`. `PlatformBuilds::Available` carries it. `PlatformShapes::new` refuses defaults outside the limits.
- `DataPlane` gains `shape: Option<ClusterShape>`, `pending_shape: Option<ClusterShape>` and `reshape_failure: Option<String>`. `DataPlane::to_build` takes the shape.
- `DataPlane::request_reshape(shape)` is refused with these errors:
  - `ReshapeError::NotPlatformBuilt` for a plane without a blueprint;
  - `ReshapeError::NotActive` unless the plane is `active` or `draining`;
  - `ReshapeError::AlreadyPending`, unless the pending shape waits for another attempt after an unfinished one: `reshape_failure` is then set, and the new shape replaces it.

  Otherwise it sets `pending_shape` and clears `reshape_failure`.
- `ReshapeError::TooSmall` when the capacity of the new shape cannot hold the resources already placed on the plane (`PlaneLoad`).
- Port `PlatformNodeCatalog::node_types(region) -> Vec<NodeTypeOffer { name, cpu_millis, memory_mib, monthly_price: Money }>`, implemented by `autharie-scaleway` with the platform account. Monthly price is the hourly price times 720.
- `ClusterProvisioner` gains `reshape(id, &ClusterShape) -> Result<Capacity, CoreError>`.
- `ProvisionTarget::Platform` carries the shape. The worker builds what the plane says, not what the chart says.

`DataPlaneService`:

- `build_dataplane` takes an optional shape, defaulting to `PlatformShapes::launch`. It calls `admit`, then `admit_in_fleet` with the nodes in use, before anything is written.
- `reshape_dataplane(identity, id, shape)` requires `OperateFleet` and runs these checks:
  1. `admit`;
  2. `admit_in_fleet` with the growth only (new `max_nodes` minus applied `max_nodes`, at least 0);
  3. the capacity check against `PlaneLoad`;
  4. `request_reshape`.

  It saves the plane and records `dataplane.reshape_requested` in the fleet audit trail.
- `shape_options(identity, region)` requires `ViewEstate`. It returns:
  - the limits;
  - the two defaults;
  - the allowed node types with their resources and monthly price;
  - the fleet cap and the nodes in use.

`DeploymentService::place_on_exclusive` gives the plane `PlatformShapes::starter` and calls `admit_in_fleet` first. A refusal writes no plane, deployment or subscription row.

Cluster worker:

- `ClusterQueue::claim_reshapes(lease, limit)` claims planes with a pending shape and no live claim.
- For each claim, the worker calls `provisioner.reshape`.
  - On success, `complete_reshape(id, shape, capacity)` makes the pending shape the applied one, sets the capacity and clears the pending shape.
  - When the provider took the shape but the cluster did not finish moving to it (`ProvisionError::ReshapeUnfinished`), `defer_reshape(id, reason, retry_after)` keeps the pending shape, stores the reason and lets the plane be claimed again an hour later. A claim clears the reason while the attempt runs.
  - On any other failure, `fail_reshape(id, reason)` clears the pending shape and stores the readable reason. The plane keeps its status, its applied shape and its capacity.
- `teardown_candidates` also returns a shared plane with a blueprint that meets three conditions: it is `disabled`, no deployment with `deleted_at IS NULL` is on it, and it has unreleased resources.

`ScalewayProvisioner::reshape` (platform account only):

- Same node type: `PATCH` the pool with `autoscaling = min < max`, `min_size`, `max_size`, and a `size` clamped into the new bounds. Wait until the pool is `ready`.
- Other node type:
  1. Create a pool named `autharie-pool-<8 hex>` with the new shape and record it in `cluster_inventory`.
  2. Wait until it is `ready`.
  3. Delete the old pool, wait until it is gone, and mark it released.
  4. If the new pool never becomes ready, delete it and keep the old one.
- Every other pool of the plane is deleted at the end, once the wanted one is `ready`.
- The reshape is unfinished, not failed, when the provider does not answer, when a pool that took the `PATCH` is not `ready` in time, and when a pool that has to go cannot be deleted.
- Return the capacity of the new shape: node resources times `max_nodes`, and the larger of `volume_gib` and the volume already placed.

API:

- `POST /platform/dataplanes` accepts `shape: { node_type, min_nodes, max_nodes, volume_gib }`, optional.
- `PUT /platform/dataplanes/{id}/shape` with the same body answers `202` and returns the data plane.
- `GET /platform/dataplanes/shape-options?region=` returns `ShapeOptionsResponse`.
- The data plane views carry `shape`, `pending_shape` and `reshape_failure`.

Persistence: migration `platform_cluster_shape`.

- `data_planes` gains:
  - `node_type TEXT`, `min_nodes INT`, `max_nodes INT` and `volume_gib INT`, all NULL exactly when `blueprint` is NULL;
  - `pending_shape JSONB NULL`;
  - `reshape_failure TEXT NULL`;
  - `reshape_claimed_until TIMESTAMPTZ NULL`.
- Existing rows with a blueprint are backfilled with the previous chart defaults: `launch` gets `DEV1-M`, 3 to 10 nodes, 500 GiB; `starter` gets `DEV1-M`, 2 nodes, 40 GiB.
- A partial index covers planes with `pending_shape IS NOT NULL`.

Chart and arguments:

- `platformClusters.limits`:
  - `nodeTypes: [DEV1-M, DEV1-L]`;
  - `minNodes: 1`, `maxNodes: 3`;
  - `maxVolumeGib: 100`;
  - `fleetMaxNodes: 6`.
- The limits are passed as these environment variables, with the same defaults in `PlatformClustersArgs`:
  - `AUTHARIE_PLATFORM_NODE_TYPES` (comma separated);
  - `AUTHARIE_PLATFORM_LIMIT_MIN_NODES`, `AUTHARIE_PLATFORM_LIMIT_MAX_NODES`;
  - `AUTHARIE_PLATFORM_LIMIT_MAX_VOLUME_GIB`;
  - `AUTHARIE_PLATFORM_FLEET_MAX_NODES`.
- New defaults:
  - `launch`: `DEV1-M`, 1 to 3 nodes, 100 GiB;
  - `starter`: `DEV1-M`, 2 to 2 nodes, 40 GiB.

Errors:

- `ShapeError` maps to `400 E_INVALID_SHAPE`, naming the field. `FleetCapReached` maps to `409 E_FLEET_CAP_REACHED`, with the cap, the nodes in use and the nodes asked for.
- `ReshapeError::NotPlatformBuilt`, `NotActive` and `AlreadyPending` map to `409 E_RESHAPE_REFUSED`. `TooSmall` maps to `409 E_SHAPE_TOO_SMALL`.

Console: a separate PR in `autharie/console`.

- The build sheet gains the shape fields, which take their defaults, choices and bounds from `shape-options`. It also shows an estimated monthly cost (node price times `max_nodes`, nodes only) and the fleet use (`in use / cap`).
- A "Change shape" sheet on a platform-built plane uses the same fields and cost. It shows the pending shape and the last failure.
- A disabled or failed plane with no live deployment has a "Delete" action.

## Acceptance

Shape at build:

- `@spec-shape-1` Scenario: an operator builds a Launch plane with no shape. Then the plane has the chart's Launch shape, and the worker asks the provisioner for that shape.
- `@spec-shape-2` Scenario: an operator builds with `{ node_type: DEV1-L, min_nodes: 1, max_nodes: 2, volume_gib: 50 }`. Then the answer is `202` and the plane carries that shape.
- `@spec-shape-3` Scenario: the shape names a node type outside the list, or `max_nodes: 4`, or `min_nodes: 0`, or `volume_gib: 200`. Then each answer is `400 E_INVALID_SHAPE` naming the field, and no plane exists.
- `@spec-shape-4` Scenario: platform clusters with 5 nodes in use and a build with `max_nodes: 2`. Then the answer is `409 E_FLEET_CAP_REACHED` and no plane exists.
- `@spec-shape-5` Scenario: a Starter deployment is asked while the fleet has 5 nodes in use and the Starter shape has 2. Then it is refused with `E_FLEET_CAP_REACHED`, and no plane, deployment or subscription row exists.
- `@spec-shape-6` Scenario: a disabled plane whose resources are all released. Then its nodes are not in use.

Reshape:

- `@spec-shape-7` Scenario: an operator changes an active Launch plane from 1..2 to 1..3 `DEV1-M` nodes. Then the answer is `202`, the plane has that pending shape, and the fleet audit trail has `dataplane.reshape_requested`.
- `@spec-shape-8` Scenario: the worker claims that plane and the node type is unchanged. Then the pool is patched with the new bounds, the pending shape becomes the applied shape, and the capacity is recomputed for 3 nodes.
- `@spec-shape-9` Scenario: the pending shape changes the node type to `DEV1-L`. Then a new pool is created and recorded, the old pool is deleted and marked released, and the applied shape names `DEV1-L`.
- `@spec-shape-10` Scenario: the new pool never becomes ready. Then the new pool is deleted, the old pool stays, the pending shape is cleared, `reshape_failure` holds the reason, and the plane stays `active`.
- `@spec-shape-11` Scenario: a new shape whose capacity is below the resources already placed on the plane. Then the answer is `409 E_SHAPE_TOO_SMALL`.
- `@spec-shape-12` Scenario: a plane with a pending shape, a plane in `provisioning`, and a plane registered through `POST /dataplanes`. Then a reshape of each is `409 E_RESHAPE_REFUSED`.
- `@spec-shape-13` Scenario: an active Starter plane is reshaped. Then it follows `@spec-shape-8`.
- `@spec-shape-14` Scenario: a reshape that grows `max_nodes` past the fleet cap. Then it is `409 E_FLEET_CAP_REACHED`. A reshape that keeps or lowers `max_nodes` is never refused by the cap.

Options:

- `@spec-shape-15` Scenario: `GET /platform/dataplanes/shape-options?region=fr-par`. Then it lists only the allowed node types with resources and monthly price, the limits, both defaults, the cap and the nodes in use. Without `ViewEstate` the answer is `403`.

Removal:

- `@spec-shape-16` Scenario: an active Launch plane with no live deployment is disabled. Then the teardown worker releases its cluster, and `DELETE /dataplanes/{id}` then answers `204`.
- `@spec-shape-17` Scenario: a disabled Launch plane still hosts a deployment with `deleted_at IS NULL`. Then the worker leaves its cluster, and `DELETE` answers `409`.

Configuration:

- `@spec-shape-18` Scenario: the Launch default has `max_nodes: 10` and the limit is 3. Then the control plane refuses to start, naming the value.

## Unfinished reshapes

- `@spec-shape-19` Scenario: the provider took the new size but the pool is not ready in time, or the old pool cannot be deleted. Then the pending shape stays, `reshape_failure` holds the reason, and the worker applies the same shape again an hour later.
- `@spec-shape-20` Scenario: an operator requests another shape while an unfinished one waits for its next attempt. Then the new shape replaces it and is applied at the next pass.
