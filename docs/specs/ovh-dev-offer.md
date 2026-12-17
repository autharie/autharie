# Dev offer on OVHcloud

Spec id: `ovhdev`. Acceptance tags are `@spec-ovhdev-<n>`.

## Goal

A Dev deployment can be built on OVHcloud Managed Kubernetes: one cluster per deployment on the free plan, one `d2-4` node, in GRA11, DE1, SBG5 or UK1. Same offer, price and behaviour as Dev on Kapsule (`dev-offer.md`).

## Context

- ADR 0020: a second adapter, `OvhKubeProvisioner`, behind the same `ClusterProvisioner` port, chosen by the plane's `provider`.
- `Provider` has one variant, `Scaleway`; `data_planes.provider` and the cloud credentials table check `IN ('scaleway')`. The worker type names `ScalewayProvisioner` (`apps/control-plane/src/customer_cloud.rs`). `place_on_exclusive` defaults to Scaleway.
- OVH API (schema `https://eu.api.ovh.com/1.0/cloud.json`, read 2026-12-17):
  - `POST /cloud/project/{serviceName}/kube` with `name`, `region`, `version` (`1.32` to `1.36`), `plan`, `updatePolicy` and `nodepool` (`name`, `flavorName`, `desiredNodes`, `minNodes`, `maxNodes`, `autoscale`, `monthlyBilled`, `antiAffinity`) answers a `cloud.kube.Cluster` with `id`, `status` and `nodesUrl`.
  - `GET .../kube/{kubeId}` and `.../nodepool` give `status` (`READY`, `INSTALLING`, `ERROR`, `USER_QUOTA_ERROR`, …) and `availableNodes`. A node can be `FLAVOR_OUT_OF_STOCK_ERROR`.
  - `POST .../kube/{kubeId}/kubeconfig` answers `{ content }`.
  - `GET .../kube` lists cluster ids; `GET .../kube/{kubeId}` carries the `name` given at creation.
- The first production build (2026-12-17) had its `POST .../kube` cut by the client's 10 s timeout. The creation waits up to 120 s, and a cluster named `autharie-<data plane id>` is taken over instead of created again: before creating, and after a creation that failed without an answer from OVH.
  - `DELETE .../kube/{kubeId}` removes the cluster and its pools.
- `autharie-ovh` signs calls (application key and secret, consumer key, `$1$` SHA1) inside `OvhDnsProvider`.
- On a Kapsule Dev node the stack requests about 1.56 cores before the FerrisKey API's 500m (2026-12-16). A `d2-4` has 2 vCPU and 4 GB.

Decisions taken on 2026-12-17:

- Only Dev on OVHcloud for now; Starter and Launch stay on Scaleway.
- Free plan, `d2-4`, one node, no autoscaling, hourly billing.
- Keep `d2-4` and lower the requests of the stack on OVHcloud, measured on the first build.
- Locations come from `platform_locations` (spec `capacity`): rows `ovh/GRA11`, `ovh/DE1`, `ovh/SBG5`, `ovh/UK1` are seeded closed; staff open them after the first build is checked.

## Glossary

| Term | Definition | Rejected synonym |
| --- | --- | --- |
| MKS | OVHcloud Managed Kubernetes Service. | kapsule |
| nodes URL | `nodesUrl` of an MKS cluster, expected to resolve to its nodes' public IPs. | |

## Invariants

- A provider names the blueprints it builds (`Provider::can_build`): Scaleway builds all three, OVHcloud only Dev. Placement refuses any other pair with 422 `RegionNotBuildable`, through `LocationUse::offers`.
- Everything the OVH adapter creates is recorded in the inventory before the next call, and teardown deletes it whatever state the build stopped in.

## Changes

Domain:

- `Provider::Ovh` (`ovh`, display "OVHcloud"); `Provider::can_build` answers Dev only for it.
- `ProvisionTarget::Platform` and `BootstrapTarget::Platform` carry the provider.

Migration: `ovh` in `data_planes_provider_known` and `platform_locations`' provider check; seed the four OVH rows closed.

`autharie-ovh`:

- Module `client`: the signed client, its time sync and its errors, shared by `dns` and `kube`.
- Module `kube`, `OvhKubeProvisioner` (Dev only; another blueprint or a customer target answers `CoreError::ProvisioningUnavailable`):
  1. `POST kube` with `name` `autharie-<plane id>`, the region, `version` from config, `plan` from config (`free`), `updatePolicy` `MINIMAL_DOWNTIME`, one pool `default`: `flavorName` from config (`d2-4`), `desiredNodes`, `minNodes`, `maxNodes` 1, `autoscale` false, `monthlyBilled` false. Record `ResourceKind::Cluster` with the cluster id.
  2. Poll the cluster until `READY` and the pool until `availableNodes` is 1. `USER_QUOTA_ERROR` → `QuotaExceeded`; `FLAVOR_OUT_OF_STOCK_ERROR` → `RegionUnavailable`; `ERROR` or the poll budget spent → failure.
  3. `POST kubeconfig`, then the Helm bootstrap as on Kapsule.
  4. `gateway_address` = `nodesUrl`; `egress_address` none.
  - Teardown: `DELETE kube`, then poll until 404, then mark released.
- Worker: `PlatformProvisioners { scaleway, ovh: Option<_>, data_planes }` implements `ClusterProvisioner`: a build goes by the request's provider, teardown, resize and reshape by the plane's recorded provider (`ProviderLookup`, Scaleway when the plane has no record). OVH not configured → `CoreError::ProvisioningUnavailable`.

Configuration (`platformClusters.ovh` in the control plane chart, `AUTHARIE_PLATFORM_OVH_*`): `ENABLED`, `ENDPOINT` (`ovh-eu`), `APPLICATION_KEY`, `APPLICATION_SECRET`, `CONSUMER_KEY` (rights on `/cloud/project/{id}/kube*`), `PROJECT_ID`, `DEV_FLAVOR` (`d2-4`), `KUBE_VERSION` (`1.36`), `PLAN` (`free`). Credentials from an existing Secret.

Bootstrap values for a Dev build on OVHcloud: those of a Kapsule Dev build, with lower requests: FerrisKey API 200m instead of 500m; KEDA's three pods (`operator`, `metricServer`, `webhooks`) 25m each instead of 100m, and 64Mi, 48Mi and 32Mi of memory instead of 100Mi; the Envoy Gateway controller 25m and 96Mi instead of 100m and 256Mi; the data plane operator and the Envoy proxy 64Mi instead of 128Mi.

The first build (2026-12-17) measured the `d2-4`: 1840m and 1970Mi allocatable, OVH's own pods requesting 496Mi. With the Kapsule numbers the stack requested 1628Mi and the deployment's database (512Mi) stayed Pending. The pods used about 540Mi in total, so the memory requests above sit at about 1.2 to 2 times what each pod used. With them, a running deployment leaves about 146Mi and 106m free.

Stock: OVH locations follow `platform_locations` like any other. `make openapi` adds `ovh` to `Provider`.

## Out of scope

- Starter and Launch on OVHcloud (private network, gateway, fixed egress).
- Customer cloud on OVHcloud.
- An OVH firewall in front of the node.

## Acceptance

- `@spec-ovhdev-1` Scenario: `Provider::parse("ovh")` gives `Ovh`; `GET /providers` lists it.
- `@spec-ovhdev-2` Scenario: a Starter deployment on `ovh/GRA11`. Then 422 `RegionNotBuildable`; a Dev one on an open `ovh/GRA11` with room is placed on an exclusive plane with provider `ovh`.
- `@spec-ovhdev-3` Scenario: the OVH fake builds a Dev plane. Then the calls are create cluster (with the plan, flavor, one node and no autoscaling), poll, kubeconfig, in that order; the inventory holds the cluster before the first poll; `gateway_address` is the `nodesUrl`.
- `@spec-ovhdev-4` Scenario: the cluster goes `USER_QUOTA_ERROR`. Then the build fails with `QuotaExceeded` and the cluster is deleted.
- `@spec-ovhdev-5` Scenario: teardown of an OVH plane. Then `DELETE kube`, polled until gone, then the inventory row is released; a 404 on delete counts as done.
- `@spec-ovhdev-6` Scenario: the worker gets a plane with provider `ovh` and OVH is not configured. Then the build fails with `ProvisioningUnavailable` and nothing is called.
- `@spec-ovhdev-7` Scenario: bootstrap values of a Dev build on OVHcloud. Then the API requests 200m and KEDA's pods 25m; a Kapsule Dev build keeps 500m.
- `@spec-ovhdev-8` Scenario: the DNS client and the kube client sign a call the same way (shared `client` module test vector).

## Risks

| Item | Owner |
| --- | --- |
| `nodesUrl` may not resolve to the nodes' public IPs. Check with `dig` on the first build; if not, the deployment needs an A record to the node's external IP, updated when the node changes. | Nathael |
| `hostPort` on 80 and 443 depends on the MKS CNI. Check the node IP answers on 443 after the first build. | Nathael |
| MKS nodes have no security group we control: NodePorts and other node ports may be reachable. Dev runs no NodePort Service; check with a port scan of the first node. | Nathael |
| The `d2-4` allocatable may not fit the stack even with lower requests. Read `kubectl describe node` on the first build before opening a location. | Nathael |
| Kubernetes 1.36 on MKS versus 1.37 on Kapsule: the prerequisites (CNPG 1.30.1, KEDA 2.21.0, Envoy Gateway v1.9.2) must support it. | Nathael |
| An OVH plane stores the Dev shape of the Scaleway settings (`DEV1-M`); the adapter builds `d2-4` from its own config. The backoffice shows the wrong node type until shapes are per provider. | Nathael |
| The consumer key needs Cloud rights; create a dedicated OVH application for it rather than widening the DNS one. | Nathael |

## Verify (exit)

```
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
make test-integration
cargo sqlx prepare --workspace -- --all-targets
make openapi
helm lint charts/autharie-control-plane
```
