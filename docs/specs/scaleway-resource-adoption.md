# Scaleway resource adoption

Spec id: `adopt`. Acceptance tags are `@spec-adopt-<n>`.

## Goal

A resource created in a Scaleway account for a data plane is always found again, even when its creation was never answered or never recorded.

## Context

`ScalewayProvisioner` records each resource in `cluster_inventory` after the provider answers. Teardown deletes what the inventory holds and nothing else. Two cases leave a resource outside it: the request times out or answers 5xx although the resource was created, and the process stops between the answer and the record.

The OVHcloud adapter already looks a cluster up by name in the first case.

## What identifies a resource

Every resource is created with the tag `data-plane-{id}`, except the gateway network, which has no tags in the API. The list endpoints, read in the official Go SDK (`scaleway-sdk-go`, 2026-12-22):

| Kind | Endpoint | Server filter used | Checked by the adapter |
| --- | --- | --- | --- |
| private network | `GET /vpc/v2/regions/{r}/private-networks` | `project_id`, `tags` | tag |
| gateway address | `GET /vpc-gw/v2/zones/{z}/ips` | `project_id`, `tags` | tag |
| public gateway | `GET /vpc-gw/v2/zones/{z}/gateways` | `project_id`, `tags` | tag |
| gateway network | `GET /vpc-gw/v2/zones/{z}/gateway-networks` | `gateway_ids` | `gateway_id` |
| security group | `GET /instance/v1/zones/{z}/security_groups` | `project`, `tags` | tag |
| cluster | `GET /k8s/v1/regions/{r}/clusters` | `project_id`, `name` | tag |
| node pool | `GET /k8s/v1/regions/{r}/clusters/{id}/pools` | none | tag, and the name for a replacement pool |

Clusters and pools cannot be filtered by tag on the server.

## Invariants

- The adapter checks the tag (or the parent id) itself on every listed item. It never trusts the server filter alone: a filter the server ignores would otherwise lead to deleting a foreign resource.
- An item whose status is `deleting` or `deleted` is ignored.
- A resource found by tag is recorded in the inventory before anything else is done with it, so a deletion that fails is retried by the teardown queue.
- Recording a resource that was marked released makes it unreleased again.

## Behaviour

1. Before each creation, the adapter lists by tag and adopts what it finds instead of creating. A build that starts again therefore continues the interrupted one.
2. When a creation fails with a transient error, the adapter lists up to four times, one poll interval apart, and adopts what it finds. If nothing appears, the build fails as before.
3. A rollback and a teardown list every kind the account can hold (cluster and private network in a customer account, all kinds in the platform account) and delete what is found together with the recorded resources, in the usual order.
4. A reshape that finds an unrecorded node pool in the cluster removes it, as it does for a pool left by an earlier reshape.
5. A teardown with an empty inventory still lists. If the account cannot be reached for good (credential gone or refused, platform account not configured), it ends without error, as before: nothing is known to exist there.

## Acceptance

1. A creation that answers 504 while the resource exists is adopted, and is not sent twice.
2. A build that starts again reuses the tagged resources, and ignores a resource of another data plane and one being deleted.
3. A creation that failed and left nothing fails the build after four looks, and deletes nothing.
4. An adopted security group only gets the ports it misses.
5. A teardown deletes tagged resources absent from the inventory, and leaves those of another data plane alone.
6. An unrecorded resource whose deletion fails stays in the inventory.
7. With an empty inventory, a refused key ends the teardown and an outage does not.
8. A reshape removes an unrecorded node pool.

## Out of scope

- A resource that becomes visible only after the rollback has listed. The four attempts of point 2 cover the delay seen in practice.
- Resources left in a zone or a region the data plane no longer points at.
