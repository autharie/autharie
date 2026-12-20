# Probing restricted deployments from their data plane

Spec id: `probedp`. Acceptance tags are `@spec-probedp-<n>`.

## Goal

A deployment restricted to an allow list is never reported unreachable, nor its uptime lowered, because the control plane's own address is not on that list.

## Context

Seen on `matos` (2026-12-20, 22:12 UTC): its owner restricted it to one address, and `deployment.unreachable` opened a minute later.

- The control plane probes every live deployment every 60 s (`PROBE_INTERVAL_SECONDS`) on its public URL (`autharie-api/src/deployment_reachability.rs`). Every result is stored in `deployment_reachability_checks` and counts toward uptime. A failed check opens `deployment.unreachable`.
- A restricted deployment has a `SecurityPolicy` with `defaultAction: Deny` on its route (`autharie-operator-core/src/infrastructure/edge.rs`). The control plane's address is not in the list, so Envoy answers 403 and the probe counts a failure.
- Herald already reaches each FerrisKey over cluster DNS, at `http://deployment-<id>-api.<ns>.svc.cluster.local:3333/api/metrics` (`herald-core/src/infrastructure/usage/ferriskey.rs`). The tenant NetworkPolicy admits the release namespace, so Herald can reach the pods.

## Decisions

| Question | Decision |
| --- | --- |
| Which deployments use the in-cluster result | Restricted ones only. Open deployments keep the public probe, which also sees DNS, TLS and load balancer failures. |
| No fresh in-cluster result | Unobserved: no check stored, no signal opened or closed. `dataplane.heartbeat_stale` covers a silent data plane. |
| Data plane whose Herald never reported one | Public probe, as today. |
| `matos` checks since 22:12 UTC | Deleted once, by hand, after the fix ships (query below). |

## Glossary

| Term | Definition | Rejected synonym |
| --- | --- | --- |
| instance health | Whether a deployment's FerrisKey answered `/api/health/ready` from inside its own cluster, as last reported by Herald. | internal probe |
| fresh | An instance health received by the control plane less than 150 s ago (two and a half probe intervals). | recent |

## Invariants

- At most one stored check per deployment per probe tick, whatever the source. Uptime counts checks (`failed * PROBE_INTERVAL_SECONDS`), so two writers would double count. [test]
- An open deployment is probed exactly as before. [test]
- A restricted deployment is never probed through its public URL once its data plane has reported instance health for it. [test]
- Herald reports only deployments it owns. The control plane ignores an entry for a deployment that is not on the reporting data plane. [test]
- Freshness is measured with the control plane's clock (receipt time), never with Herald's. [type: the column is written by the control plane]

## Design

Herald (`herald-core`, `apps/herald`):

- A port `InstanceHealthSource` with one call: is this deployment's FerrisKey ready. Adapter: GET `http://deployment-<id>-api.<ns>.svc.cluster.local:3333/api/health/ready`, 5 s timeout, ready iff 2xx.
- A task every 60 s: for each FerrisKey deployment in `DeploymentRegistry` that has a namespace, check it (concurrently), then send the batch with a new `ControlPlaneRepository::report_instance_health`. Failures are logged and dropped; the next tick sends a new batch. Keycloak deployments are not checked.
- `DeploymentRegistry` keeps the kind and namespace next to the organisation, so the task reads the owned deployments without a second listing.

Control plane:

- Migration: table `deployment_instance_health (deployment_id UUID PRIMARY KEY REFERENCES deployments ON DELETE CASCADE, ready BOOLEAN NOT NULL, reported_at TIMESTAMPTZ NOT NULL)`. Latest value only, upserted.
- `POST /dataplanes/{dataplane_id}/instance-health`, body `{ "checks": [{ "deployment_id": uuid, "ready": bool }] }`. Herald identity only (same rule as the heartbeat). Entries for deployments not on that data plane are skipped. Response `{ "data": { "recorded": <count> } }`.
- The probe loop: for a deployment whose `network_access` is `Restricted` and that has an instance health row, the check is that row's `ready` when fresh, and nothing at all when stale. Every other deployment is probed on its public URL as today. Recording, signal opening and closing are unchanged.

## Out of scope

- Keycloak deployments (no in-cluster check yet: public probe as today).
- Watching the edge of a restricted deployment (DNS, certificate, load balancer). Accepted loss.
- Whether Envoy sees the real client address behind the cloud load balancer. Separate issue.
- Accepting a bare address without a prefix in the allow list.

## Acceptance

1. Herald sends one batch per minute with one entry per owned FerrisKey deployment, `ready = true` when `/api/health/ready` answers 2xx, `false` on any other status, a timeout or a connection error.
2. A deployment Herald does not own, or a Keycloak one, or one without a namespace, is not in the batch.
3. The endpoint upserts one row per entry on the reporting data plane, with `reported_at` set by the control plane, and skips the others.
4. The endpoint refuses a caller that is not Herald.
5. A restricted deployment with a fresh `ready = true` row gets a reachable check and its open signal closes. No HTTP request goes to its public URL.
6. A restricted deployment with a fresh `ready = false` row gets an unreachable check and opens `deployment.unreachable` (same start-up grace as today).
7. A restricted deployment with a stale row gets no check, and its signal is neither opened nor closed.
8. A restricted deployment with no row is probed on its public URL, as today.
9. An open deployment is probed on its public URL, whatever rows exist.

## Matos history (manual, after release)

Run against prod only after review, inside a transaction, checking the count before commit:

```sql
BEGIN;
DELETE FROM deployment_reachability_checks
WHERE deployment_id = (SELECT id FROM deployments WHERE name = 'matos' AND deleted_at IS NULL)
  AND reachable = false
  AND checked_at >= '2026-12-20 22:12:00+00'
  AND checked_at <  '<time the fix reached prod>';
-- expect roughly one row per minute in that window
COMMIT;
```

## Verify (exit)

```
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
REQUIRE_DATABASE_URL=1 make test-integration
cargo sqlx prepare --workspace --check -- --all-targets
make openapi && git diff --exit-code openapi.json
```

## Verify (loop)

```
cargo nextest run -p herald-core instance_health
cargo nextest run -p autharie-api deployment_reachability instance_health
```
