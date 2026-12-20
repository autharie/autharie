# Starter offer on OVHcloud

Spec id: `ovhstarter`. Acceptance tags are `@spec-ovhstarter-<n>`.

## Goal

A Starter deployment can be built on OVHcloud Managed Kubernetes: one cluster of three `d2-4` nodes per deployment, a fixed egress IP through an OVH gateway, an Octavia load balancer in front, the Gateway AI included. Sold at 179,99 € HT a month, 5 000 MAU announced.

## Context

- Starter exists on Scaleway (`offers-launch-starter.md`): exclusive plane, `Topology::HIGH_AVAILABILITY` (two replicas, two database instances), private network, Public Gateway, private nodes, `LoadBalancer` Service.
- Dev builds on OVHcloud (`ovh-dev-offer.md`, ADR 0020): `OvhKubeProvisioner`, free plan, one `d2-4`, no network of its own. `Provider::can_build` answers Dev only for OVHcloud.
- `Offer::Starter` resources are 1000m / 2048 MiB / 10 GiB, provisional. They do not fit beside the stack on `d2-4` nodes. Dev measured the FerrisKey API at 61 Mi idle and 579 Mi at peak.
- Starter builds keep agents off and the FerrisKey API BestEffort; Dev turns agents on and gives the API requests.
- OVH API (schema `https://eu.api.ovh.com/1.0/cloud.json`, read 2026-12-18):
  - `POST /cloud/project/{id}/network/private` with `name`, `regions`, `vlanId` answers a `cloud.network.Network` (`id`, `regions[].openstackId`).
  - `POST .../network/private/{networkId}/subnet` with `region`, `network` (CIDR), `start`, `end`, `dhcp`, `noGateway`.
  - `POST /cloud/project/{id}/region/{region}/network/{networkId}/subnet/{subnetId}/gateway` with `name`, `model` answers a `cloud.Operation`; `GET .../region/{region}/gateway/{id}` gives `externalInformation` (the public IP) and `status`; `DELETE` the same path.
  - `POST /cloud/project/{id}/kube` accepts `privateNetworkId` (OpenStack id), `nodesSubnetId`, `loadBalancersSubnetId` and `privateNetworkConfiguration` (`defaultVrackGateway`, `privateNetworkRoutingAsDefault`).
  - `GET /cloud/project/{id}/vrack` tells whether the project has a vRack. `GET .../region/{region}/loadbalancing/loadbalancer` lists the load balancers.

Decisions taken on 2026-12-18: ADR 0021 (free plan, vRack, managed gateway `s`, Octavia through the Service), three `d2-4` nodes, Starter resources 500m / 512 MiB / 10 GiB on every provider, Gateway AI included in Starter on every provider.

Commercial (2026-12-18, set in the backoffice, not in code): Starter tier 179,99 € HT, description "jusqu'à 5 000 MAU", `limits.deployments` set. Dev tier 29,99 € HT, "jusqu'à 1 000 MAU" (the prod row was at 0 € on 2026-12-18).

## Glossary

| Term | Definition | Rejected synonym |
| --- | --- | --- |
| OVH gateway | The OVH managed router (model `s`) on a Starter cluster's subnet; its public IP is the plane's `egress_address`. | public gateway (the Scaleway resource) |
| vRack | The OVH private layer 2 network a project must be attached to before it can hold private networks. | VPC |

## Invariants

- OVHcloud builds Dev and Starter, nothing else. [unit test on `Provider::can_build`]
- A Starter build on OVHcloud records the private network, the subnet, the gateway and the cluster in the inventory, each before the next call. [unit test against the OVH fake]
- A Starter cluster on OVHcloud routes egress through its gateway: `privateNetworkRoutingAsDefault` true, `defaultVrackGateway` the subnet's gateway address. [unit test on the request body]
- Teardown deletes, in order: the load balancers named for the cluster, the cluster, the gateway, the subnet, the network; whatever step the build stopped at. [unit test on teardown order]
- A Dev build on OVHcloud is unchanged: no network, no gateway. [existing tests]
- Two Starter builds in one project never share a VLAN id. [unit test on the id choice; the OVH conflict answer is retried]

## Changes

Domain:

- `Provider::can_build`: OVHcloud builds `Dev` and `Starter`.
- `Offer::Starter` resources: 500 millicores, 512 MiB, 10 GiB.
- `ResourceKind::Subnet` (`subnet`).

Migration `20270101000004_ovh_starter`: `subnet` in `cluster_inventory_kind_known`.

`autharie-ovh`, `OvhKubeProvisioner`, Starter blueprint:

1. `GET vrack`; none → `ProvisionError` "the OVH project has no vRack".
2. Private network named `autharie-<plane id>` in the plane's region, `vlanId` the lowest id from 1 to 4094 that no network of the project uses; a conflict answer picks the next one. A network found under that name is taken over. Record `PrivateNetwork`.
3. Subnet `10.10.0.0/24`, `start` 10.10.0.10, `end` 10.10.0.250, `dhcp` true, `noGateway` false. Record `Subnet`.
4. Gateway named `autharie-<plane id>`, model from config (`s`), on that subnet. Poll until `active`, find it by name. Record `PublicGateway`. Its public IP is the `egress_address`.
5. Cluster as for Dev, plus `privateNetworkId` (the network's OpenStack id in the region), `nodesSubnetId` and `loadBalancersSubnetId` (the subnet), `privateNetworkConfiguration` `{ privateNetworkRoutingAsDefault: true, defaultVrackGateway: "10.10.0.1" }`; pool of `STARTER_NODES` (3) `STARTER_FLAVOR` (`d2-4`), no autoscaling. Record `Cluster`.
6. Poll, kubeconfig and Helm bootstrap as Dev. `gateway_address` none: Herald reports the load balancer's address, as on Scaleway Starter.

Capacity: flavor size times node count.

Teardown: when the plane has a private network, read the cluster's region, list the region's load balancers and delete those whose name contains the OVH cluster id, wait until each is gone, then delete its floating IP; `DELETE kube` and wait for 404; delete the gateway and wait; delete the subnet; delete the network (no wait: nothing is deleted after it). Each step marks its record released. A 404 counts as done. A Dev plane never lists load balancers, so its consumer key needs no new right.

Recorded ids: `PrivateNetwork` is the OVH network id (`pn-…`), `Subnet` is `<network id>/<subnet id>`, `PublicGateway` is `<region>/<gateway id>`.

Bootstrap values for a Starter build, every provider: `agents.enabled: true`, `sharedDatabase.enabled: false`, `operator.ferriskeyApiResources.requests` 500m and 512Mi. On OVHcloud also the lean requests of OVH Dev (KEDA, Envoy Gateway controller, operator, Envoy proxy): `lean` becomes "provider is OVHcloud". The Service stays `LoadBalancer`; no `hostPorts`, no token rate limit (the load balancer hides the client address).

Expected memory budget on three `d2-4` (5910 Mi allocatable): OVH system pods about 1 000 Mi, the lean stack about 700 Mi, two API replicas 1 024 Mi, two database instances 1 024 Mi: about 3 750 Mi requested. Checked on the first build.

Configuration (`platformClusters.ovh`, `AUTHARIE_PLATFORM_OVH_*`): `STARTER_FLAVOR` (`d2-4`), `STARTER_NODES` (3), `GATEWAY_MODEL` (`s`). The consumer key needs rights on `/cloud/project/{id}/network/*`, `/cloud/project/{id}/region/*` and `/cloud/project/{id}/vrack` beside `kube*`.

Stock: Starter on an OVH location follows `platform_locations` as Dev does. `make openapi` refreshes the inventory kind.

## Out of scope

- MAU metering and MAU billing. FerrisKey does not expose an active users counter (Herald has none to report, no `active_users` row in prod on 2026-12-18). Separate spec, with a FerrisKey change. Starter is billed at its flat price meanwhile.
- The standard MKS plan, private nodes, an OVH firewall in front of the nodes.
- Launch on OVHcloud; customer cloud on OVHcloud.
- Moving a deployment between Dev and Starter, or between providers.
- Setting the tier prices (backoffice).

## Acceptance

- `@spec-ovhstarter-1` Scenario: `Provider::Ovh.can_build`. Then true for Dev and Starter, false for Launch.
- `@spec-ovhstarter-2` Scenario: a Starter deployment on an open `ovh/GRA11` with room. Then it is placed on an exclusive plane with provider `ovh` and blueprint `starter`.
- `@spec-ovhstarter-3` Scenario: the OVH fake builds a Starter plane. Then the calls are vRack check, create network, create subnet, create gateway, poll gateway, create cluster, poll, kubeconfig, in that order, and the inventory holds each resource before the next call.
- `@spec-ovhstarter-4` Scenario: that cluster creation. Then the body has `privateNetworkId`, `nodesSubnetId`, `loadBalancersSubnetId`, `privateNetworkRoutingAsDefault` true, `defaultVrackGateway` 10.10.0.1, and a pool of 3 `d2-4` without autoscaling.
- `@spec-ovhstarter-5` Scenario: the build completes. Then the plane's `egress_address` is the gateway's public IP and `gateway_address` is null until Herald reports one.
- `@spec-ovhstarter-6` Scenario: the project has no vRack. Then the build fails with that reason and the inventory is empty.
- `@spec-ovhstarter-7` Scenario: VLAN ids 1 and 2 are taken. Then the network is created with 3; a conflict on 3 retries with 4.
- `@spec-ovhstarter-8` Scenario: the build fails at the cluster. Then teardown deletes the gateway, the subnet and the network, and no record is left unreleased.
- `@spec-ovhstarter-9` Scenario: a built Starter plane is torn down with one load balancer named for its cluster and one for another cluster. Then only the first is deleted, before the cluster; then the gateway, subnet and network go, in that order.
- `@spec-ovhstarter-10` Scenario: bootstrap values of a Starter build on Scaleway and on OVHcloud. Then both have `agents.enabled` true, `sharedDatabase.enabled` false and API requests 500m / 512Mi; only the OVHcloud one has the lean requests; neither has `hostPorts` nor `tokenRateLimit`.
- `@spec-ovhstarter-11` Scenario: `Offer::Starter.resources()`. Then 500 millicores, 512 MiB, 10 GiB.
- `@spec-ovhstarter-12` Scenario: a Dev build or teardown on OVHcloud after this change. Then its calls and values are unchanged, and its teardown lists no load balancer.

## Risks

| Item | Owner |
| --- | --- |
| The OVH cloud controller's load balancer names are not documented here. Check the name on the first build and fix the teardown filter if it does not contain the cluster id. | Nathael |
| A free plan node keeps a public interface: `NodePort` Services answer from the internet. Check with `nmap` after the first build. | Nathael |
| The `privateNetworkRoutingAsDefault` route must make egress leave from the gateway. Check with `curl ifconfig.me` from a pod on the first build. | Nathael |
| The gateway model enum values and the gateway's `externalInformation` shape are read from the schema, not from a live answer. | implementer |
| A load balancer the cloud controller made keeps its floating IP when Octavia deletes it; teardown deletes the one the load balancer reports. A floating IP the load balancer no longer reports is left behind. Check `GET /region/<region>/floatingip` after the first teardown. | Nathael |
| The memory budget is an estimate from Dev measurements. Check `kubectl describe nodes` on the first build. | Nathael |
| The 200 € of OVH credits expire on 2026-12-31: the first build should run before. | Nathael |

## Verify (exit)

```
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
REQUIRE_DATABASE_URL=1 make test-integration
make openapi
helm lint charts/autharie-dataplane charts/autharie-control-plane
```
