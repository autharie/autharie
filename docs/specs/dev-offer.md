# Dev offer

Spec id: `devoff`. Acceptance tags are `@spec-devoff-<n>`.

## Goal

A low-cost offer for development: one Kapsule cluster per deployment with a single `DEV1-M` node, no Scaleway load balancer and no Public Gateway. No SLA.

## Context

- Starter builds one Kapsule cluster per deployment (ADR 0018) with a mutualized control plane, a private network, a Public Gateway with a reserved IP, nodes without public IPs, and an Envoy Gateway behind a `LoadBalancer` Service (`autharie-scaleway/src/provisioner.rs`, `build_platform`). The load balancer and the Public Gateway cost money per deployment.
- A Kapsule pool in controlled isolation gives each node a public IP and blocks inbound traffic with a security group. The default Kapsule security group is shared by every pool of the zone and project, so it is not changed.
- Scaleway publishes `<cluster-id>.nodes.k8s.<region>.scw.cloud`, which resolves to the public IPs of the cluster's nodes. A node replaced by autohealing or an upgrade gets another IP; that name follows it.
- The DNS adapter writes a `CNAME` when the target is a hostname (`autharie-ovh`, `field_type_for`). The DNS sweep reads `data_planes.gateway_address`. Herald overwrites that column with the first `status.addresses` of the Gateway when it reports one.

Decisions taken on 2026-12-13:

- One Kapsule cluster per Dev deployment, mutualized control plane, one `DEV1-M` node.
- Envoy Gateway is kept. It takes ports 80 and 443 of the node through `hostPort`; its Service is `ClusterIP`.
- The deployment's hostname is a `CNAME` to the Scaleway nodes name. The provisioner records it as `gateway_address`; Herald on a Dev cluster does not report an address.
- Open questions are not blocking: they are listed under Risks and checked on the first build.

## Glossary

| Term | Definition | Rejected synonym |
| --- | --- | --- |
| Dev | The offer and the blueprint of a one-node cluster with a public node and no load balancer. | sandbox (a retired offer) |
| nodes name | `<cluster-id>.nodes.k8s.<region>.scw.cloud`, the DNS name Scaleway keeps pointed at the cluster's node IPs. | wildcard |

## Invariants

- `Offer::Dev` is dedicated, has `ClusterBlueprint::Dev`, one replica, a managed database, and is opened by `Feature::OfferDev` only. [unit tests on `Offer`]
- A Dev build creates no Public Gateway, no gateway IP and no gateway network. [unit test on the recorded resources]
- A Dev build's pool has public IPs and the cluster's own security group; inbound is dropped except TCP 80 and 443. [unit test on the request bodies]
- Every created security group is in the inventory before the next call, and is deleted after the pool and the cluster. [unit test on teardown order]
- A Dev plane's `gateway_address` is the nodes name from the end of the build. [unit test, SQL integration test]
- A reshape of a Dev cluster keeps public nodes and its security group. [unit test]
- Starter and Launch builds are unchanged. [existing tests]

## Changes

`offers`, `features`, `dataplane` (domain):

- `Offer::Dev`, between `Launch` and `Sandbox` in `ALL`. `mode` dedicated, `blueprint` `Some(Dev)`, `topology` single, `database` managed, `access` `Flag(Feature::OfferDev)`, `resources` 500 millicores, 512 MiB, 5 GiB. The database gets these as requests and twice the memory as its limit; at 1024 MiB its `initdb` pod did not fit on the `DEV1-M` beside the data plane stack (2026-12-15).
- `Feature::OfferDev` (`offer_dev`).
- `ClusterBlueprint::Dev` (`dev`). `PlatformShapes` gains `dev`.
- `ResourceKind::SecurityGroup` (`security_group`).
- `ProvisionedCluster.gateway_address: Option<String>`, stored by `DataPlane::provisioned` and `complete_provisioning`.
- `BootstrapTarget::Platform` carries the blueprint.

Migration `20261231000005_dev_offer`: `dev` in `data_planes_blueprint_known`, `billing_tiers_offer_known`, and the blueprint clauses of `data_planes_owner_by_mode` (as `starter`); `security_group` in `cluster_inventory_kind_known`.

Control plane configuration and chart: `platformClusters.dev` (`AUTHARIE_PLATFORM_DEV_{NODE_TYPE,MIN_NODES,MAX_NODES,VOLUME_GIB}`), default `DEV1-M`, 1, 1, 20.

Scaleway provisioner, Dev blueprint:

1. Private network, as Starter (Kapsule requires one).
2. Security group in the cluster's zone: inbound default drop, outbound default accept, stateful; rules accept TCP 80 and 443 from anywhere. Recorded as `SecurityGroup`.
3. Cluster, then pool with `security_group_id` and public IPs.
4. `gateway_address` = `<kapsule cluster id>.nodes.k8s.<region>.scw.cloud`; `egress_address` none.

Teardown order: pool, cluster, security group, then the existing kinds.

Bootstrap values for a Dev build: `gateway.service.type: ClusterIP`, `gateway.hostPorts: true`, `gateway.tokenRateLimit.requestsPerSecond: 5`, `herald.reportGatewayAddress: false`, `sharedDatabase.enabled: false`, `agents.enabled: true`, `operator.ferriskeyApiResources.requests: {cpu: 500m, memory: 128Mi}`. The shared database serves only free deployments, which never land on a Dev cluster; its 256 MiB request left a Dev database at 512 MiB unschedulable on the `DEV1-M` (2026-12-16).

The Dev offer includes the MCP gateway (decided 2026-12-16): agents, MCP servers and policies are part of what a Dev customer buys, capped by the existing per-deployment quotas (3 MCP servers, 20 policies). The gateway and the FerrisKey MCP server request 25m and 32 MiB each, which fits in what the node has left (about 224 MiB of requests). Starter and Launch builds keep agents off for now.

The FerrisKey API container was BestEffort on every data plane. On a Dev node it is the main workload and CPU-bound on logins (about 14 password logins per second saturate the node, measured 2026-12-16), so a Dev build gives it requests: 500m, leaving about 700m unreserved, and 128 MiB, leaving about 32 MiB of the node's memory requests. No limit: it peaked at 579 MiB under load. The chart carries this as `operator.ferriskeyApiResources`, which the operator reads from `AUTHARIE_FERRISKEY_API_RESOURCES` (JSON) and puts on every API container; empty keeps BestEffort, which the freemium data plane needs to pack its deployments.

A real password login costs about 100 ms of API CPU, so one client guessing passwords could take a Dev node down. A Dev build caps each client address at 5 requests per second on `/api/realms/<realm>/protocol/openid-connect/token` (logins and refreshes): the chart renders a `BackendTrafficPolicy` with a local rate limit on the Gateway when `gateway.tokenRateLimit.requestsPerSecond` is set, one `Distinct` source rule for IPv4 and one for IPv6. Over the limit Envoy answers 429. Other paths, `token/introspect` included, are not limited. Checked on Envoy Gateway v1.9.2 in k3d (2026-12-17): policy `Accepted`, 5 requests then 429, refilled each second. A per-address bucket only works when Envoy sees the client's address, which `hostPorts` should give on Kapsule (Cilium); that is to be confirmed on the next Dev build, and Starter and Launch, behind a load balancer, do not set it. The data plane chart runs every component with one image tag, so `autharie/mcp` must be tagged with the same version as the chart the control plane installs, or the two pods stay in `ImagePullBackOff`.

Bootstrap values for every platform build (Starter, Launch, Dev): `gateway.tls.secretName: autharie-wildcard-tls`, `gateway.tls.managed: true`. Herald writes the platform certificate the heartbeat carries into that Secret, as on the freemium data plane, which was installed with these values by hand. Without them a built cluster had no HTTPS listener (found on the first Dev build, 2026-12-16). The Gateway is not `Programmed` until Herald writes the Secret, a few seconds after its first heartbeat.

Data plane chart:

- `gateway.hostPorts` (default false): the `EnvoyProxy` patches the Envoy deployment so container ports 10080 and 10443 take host ports 80 and 443, with a rolling update of `maxSurge: 0`, `maxUnavailable: 1` (two pods cannot hold the same host port on one node).
- `herald.reportGatewayAddress` (default true): when false, Herald gets no `AUTHARIE_GATEWAY_NAME`/`NAMESPACE`.

Console: not in this change. `make openapi` adds `dev` to `Offer`, `ClusterBlueprint` and `Feature`.

## Out of scope

- The price of the tier (set in the backoffice).
- An SLA, backups beyond the existing archives, multi-node Dev clusters.
- Moving a deployment between Dev and another offer.

## Acceptance

- `@spec-devoff-1` Scenario: the Dev offer. Then it is dedicated, has blueprint Dev, one replica, a managed database, and is opened by `offer_dev`.
- `@spec-devoff-2` Scenario: a Dev build. Then the recorded resources are a private network, a security group, a cluster and a pool, and none of them is a gateway kind.
- `@spec-devoff-3` Scenario: a Dev build. Then the security group request drops inbound by default with rules for TCP 80 and 443, and the pool request has `security_group_id` and no `public_ip_disabled`.
- `@spec-devoff-4` Scenario: a Dev build completes. Then the plane's `gateway_address` is `<cluster id>.nodes.k8s.fr-par.scw.cloud` and `egress_address` is null.
- `@spec-devoff-5` Scenario: a Dev plane torn down. Then the security group is deleted after the pool and the cluster.
- `@spec-devoff-6` Scenario: a reshape of a Dev cluster. Then the new pool has the security group and public IPs.
- `@spec-devoff-7` Scenario: bootstrap values of a Dev build. Then `gateway.service.type` is `ClusterIP`, `gateway.hostPorts` is true, `herald.reportGatewayAddress` is false; a Starter build has none of these.
- `@spec-devoff-8` Scenario: `helm template` with `gateway.hostPorts=true`. Then the `EnvoyProxy` carries the host port patch; with `herald.reportGatewayAddress=false`, Herald has no `AUTHARIE_GATEWAY_NAME`.
- `@spec-devoff-9` Scenario: bootstrap values of a Dev build. Then `sharedDatabase.enabled` is false; a Launch build does not set it (Starter sets it since `ovh-starter-offer.md`).
- `@spec-devoff-10` Scenario: bootstrap values of a Starter, Launch or Dev build. Then `gateway.tls.secretName` is `autharie-wildcard-tls` and `gateway.tls.managed` is true; a customer cloud build has no `gateway` values.
- `@spec-devoff-11` Scenario: chart render of a Dev build. Then Herald has `GATEWAY_TLS_SECRET_NAME` and `AUTHARIE_GATEWAY_NAMESPACE` but no `AUTHARIE_GATEWAY_NAME`: it writes the managed certificate and reports no address.
- `@spec-devoff-12` Scenario: bootstrap values of a Dev build. Then `agents.enabled` is true; a Launch or customer cloud build does not set `agents` (Starter sets it since `ovh-starter-offer.md`).
- `@spec-devoff-13` Scenario: a Dev build. Then the bootstrap values set `operator.ferriskeyApiResources` to requests of 500m and 128 MiB, the chart passes them to the operator as `AUTHARIE_FERRISKEY_API_RESOURCES`, and the operator puts them on the FerrisKey API container only; a Launch build sets none and its API containers stay BestEffort (Starter sets its own since `ovh-starter-offer.md`). A value that does not parse stops the operator.
- `@spec-devoff-14` Scenario: a Dev build. Then the bootstrap values set `gateway.tokenRateLimit.requestsPerSecond` to 5 and the chart renders a `BackendTrafficPolicy` on the Gateway limiting the token endpoint per client address; a Starter build renders none.
- `@spec-devoff-15` Scenario: an instance with one replica on a data plane that sets `operator.ferriskeyApiResources`. Then its FerrisKey API Deployment uses `Recreate`; with two replicas, or with no API resources, it keeps the rolling update.
- `@spec-devoff-16` Scenario: a Dev deployment inside its maintenance window. Then no restore drill is asked for, and no `drill overdue` signal opens for it.

## Risks

| Item | Owner |
| --- | --- |
| The nodes name may cover only the cluster's "default pool". A reshape replaces the pool. Check `dig` after the first build and after a reshape. | Nathael |
| The rules Kapsule needs in a custom security group are not documented. If nodes never become ready, compare with the default Kapsule group. | Nathael |
| The token rate limit counts per client address: if Cilium's `hostPort` hides it, every client shares 5 requests per second. Check the source address in Envoy's access log after the next Dev build. | Nathael |
| `hostPort` depends on the Kapsule CNI supporting it. Check that port 80 answers on the node IP after the first build. | Nathael |
| One node: a node replacement or an upgrade is downtime. | accepted (no SLA) |
| One API replica and no room for a second: a FerrisKey version change, or any other change of the API pod, stops the API until the new pod is ready. | accepted (no SLA) |
| No restore drill: a Dev archive is never proven by a restore, and `last_verified_restore_at` stays empty. | open |
| Egress has no fixed IP: allow lists on the customer side cannot name it. | accepted |

## Verify (exit)

```
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
make openapi
helm lint charts/autharie-dataplane charts/autharie-control-plane
helm template charts/autharie-dataplane --set gateway.hostPorts=true --set herald.reportGatewayAddress=false (plus required values)
```

Amended: 2026-12-18 acceptance 9, 12 and 13 name Launch instead of Starter: Starter builds now set agents, the shared database and API requests (`ovh-starter-offer.md`).

Amended: 2026-12-22 acceptance 15 and 16: the node has no room for a second API pod or for the throwaway instance of a drill.
