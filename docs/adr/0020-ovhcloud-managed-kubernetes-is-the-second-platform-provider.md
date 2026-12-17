# 0020. OVHcloud Managed Kubernetes is the second platform provider

Status: accepted
Date: 2026-12-17

## Context
Platform clusters are built by `ScalewayProvisioner` (ADR 0017), named directly by the control plane's worker type. ADR 0002 asks to reopen the adapter question when a second provider arrives. The Dev offer should also be sold on OVHcloud, in GRA11, DE1, SBG5 and UK1, on the free Managed Kubernetes plan with one `d2-4` node. The control plane already signs OVH API calls for DNS (`autharie-ovh`).

## Decision
OVHcloud gets a native Rust adapter beside Scaleway, `OvhKubeProvisioner`, in `autharie-ovh`, implementing the same `ClusterProvisioner` port and recording into the same inventory. The signed OVH client is moved out of the DNS provider so both use it. The worker holds one provisioner per provider in an enum-dispatched `PlatformProvisioners` and picks one from the plane's `provider`. The worker, its lease and the inventory stay shared.

## Alternatives rejected
- A generic multi-cloud tool (OpenTofu, Crossplane): rejected by ADR 0017 for Scaleway, and the reasons hold for a second provider.
- One worker per provider: two queues, two leases and two failure paths for what differs only in API calls.
- A trait object per provider: the set is closed and known at compile time, so an enum keeps static dispatch.

## Consequences
- Gains: a deployment can be built on OVHcloud with the same placement, stock, teardown and inventory.
- Costs: a second adapter to keep up with its API; `ResourceKind`, `Provider` and their SQL checks grow.
- What becomes harder: a blueprint must say which providers can build it. Only Dev builds on OVHcloud at first.
