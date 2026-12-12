# 0018. A dedicated offer gets one cluster per deployment

Status: accepted
Date: 2026-12-11

## Context
Starter, Business and Enterprise each sell a Kubernetes cluster of the customer's own. A subscription is per deployment, and the cluster differs by offer (node type, node count, database replicas). `DataPlaneAllocation::Dedicated { organisation_id }` reserves a plane to an organisation and places every dedicated deployment of that organisation on it. `DataPlaneAllocation::Customer` already ties a cluster in the customer's account to one deployment and deletes it with that deployment.

## Decision
A deployment on an offer with a blueprint gets a data plane of its own, `DataPlaneAllocation::Exclusive { organisation_id, deployment_id }`, built for it and torn down when it is deleted. `Dedicated` stays for planes an operator registers by hand for one organisation.

## Alternatives rejected
- One cluster per organisation, reusing `Dedicated`: two deployments on different offers cannot share a cluster shaped for one of them, the cost per subscription of the offer document no longer holds, and deleting a deployment cannot delete the cluster.
- Reusing `Customer` with a platform credential row: a `Customer` plane does not receive the platform certificate, and its credential belongs to an organisation.

## Consequences
- Gains: the cluster's life is the deployment's life, as for customer cloud. Price, cost and blueprint are per subscription.
- Costs: an organisation with production and staging on Starter pays for and runs two clusters.
- What becomes harder: moving a deployment to another offer means building another cluster and moving the database, which no code does today.
