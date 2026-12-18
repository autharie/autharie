# 0021. Starter on OVHcloud egresses through a managed gateway on the free plan

Status: accepted
Date: 2026-12-18

## Context
Starter is sold at 179,99 € HT a month with 5 000 MAU. It promises a cluster of its own, two replicas, a fixed egress IP a customer can put in an allow list, and an ingress load balancer. On Scaleway the same shape costs about 95 € of infrastructure a month, most of it the Public Gateway and the load balancer. On OVHcloud the Gateway S and the Load Balancer S cost about 8 € together, and the project holds 200 € of credits. OVH Managed Kubernetes has two plans: free (nodes keep a public interface) and standard (paid, nodes private by default).

## Decision
A Starter cluster on OVHcloud runs on the free plan with three `d2-4` nodes, attached to a private network of its own in the project's vRack. An OVH managed gateway (model `s`) on that network's subnet is the nodes' default route (`privateNetworkRoutingAsDefault`), so every outbound connection leaves from the gateway's IP. Ingress is the data plane chart's `LoadBalancer` Service, which the OVH cloud controller turns into an Octavia load balancer on the same subnet. The adapter creates the network, the subnet, the gateway and the cluster, and records each; it deletes the load balancers the cloud controller made before it deletes the cluster.

## Alternatives rejected
- The standard plan: private nodes and a highly available control plane, but a fixed price per cluster that the margin at 179,99 € does not carry.
- Starter on Scaleway only: about 40 € more per customer a month for the same promise.
- `hostPort` ingress as on Dev: no health-checked entry point, and a node replacement changes the customer's IP.

## Consequences
- Gains: Starter on OVHcloud at about 55 € of infrastructure a month; Scaleway Starter stays buildable.
- Costs: the project must have a vRack; one VLAN id is used per Starter cluster (at most 4 094 per project).
- What becomes harder: nodes keep a public interface, so a `NodePort` is reachable from the internet until an OVH firewall or the standard plan closes it. The load balancers are created by the cloud controller, not by the adapter, so teardown must find them by name.
