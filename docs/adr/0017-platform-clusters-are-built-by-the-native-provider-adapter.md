# 0017. Platform clusters are built by the native provider adapter

Status: accepted
Date: 2026-12-11

## Context
The Launch and Starter offers need clusters in Autharie's own Scaleway account: a shared cluster an operator asks for, and one cluster per Starter deployment. The offer document of 2026-12-11 plans an OpenTofu module `autharie-tenant` and registration in Argo CD. ADR 0002 chose a native Rust adapter for customer clusters and said to reopen when a cluster needs more than a cluster, a pool and a private network. A platform cluster also needs a public gateway, its IP and its attachment, so that condition is met.

The adapter, its inventory, its rollback, the lease-based worker (ADR 0004) and the Helm bootstrap exist and are tested. `ProvisionTarget::Platform` exists and is refused by one guard.

## Decision
Platform clusters are built by `ScalewayProvisioner`, through the same worker and inventory as customer clusters. `ProvisionTarget::Platform` carries a blueprint, the adapter reads the platform credential from its configuration, and three resource kinds are added to the inventory. The data plane stack is installed by `HelmBootstrapper` and upgraded by the existing data plane release rollout.

## Alternatives rejected
- OpenTofu run by the control plane, stack delivered by Argo CD: follows the offer document and gives a declarative `destroy`. It adds a runner, a state backend and a second build path beside customer cloud, and two systems would upgrade the data plane stack.
- OpenTofu for platform clusters and the adapter for customer clusters only: every fix to the build sequence is written twice.

## Consequences
- Gains: one build path, no new runtime, a first Starter cluster with the code that already builds customer clusters.
- Costs: each new provider resource (load balancer, extra pools for Business and Enterprise) is create, poll, record and delete code of ours.
- What becomes harder: drift between a cluster and its blueprint is not detected. Changing a blueprint does not change clusters already built. Reopen when Business and Enterprise add multi-zone pools, or if drift causes an incident.
