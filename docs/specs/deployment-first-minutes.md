# A new deployment's first minutes

Spec id: `firstmin`. Acceptance tags are `@spec-firstmin-<n>`.

## Goal

A customer who creates a deployment never sees it reported unreachable, nor its availability lowered, because of how it was started. The probe measures the deployment, not DNS caches.

## Context

Seen on the first Dev deployments (2026-12-16):

- A deployment's DNS record needs its data plane's `gateway_address` (`autharie-api/src/dns.rs`, `reconcile_deployment`). On a built cluster that address is known only once the build ends (`DataPlane::provisioned`) or once Herald reports it (Starter). Until then the record is written by the sweep, every 5 minutes (`SWEEP_EVERY`).
- Until the record exists, `<name>.autharie.fr` resolves to the `*.autharie.fr` wildcard, whose TTL is 3600 s. A resolver that asked in that window keeps the wrong answer for up to an hour: the control plane's and the customer's.
- The reachability probe (`autharie-api/src/deployment_reachability.rs`) checks every 60 s each deployment whose status is `successful`, `maintenance`, `upgrading` or `upgrade_required`, through public DNS. Every failed check is stored and counts as downtime. A failed check opens the `deployment.unreachable` signal.
- The deployment becomes `successful` when the operator reports it running, with no ordering against the DNS write.

## Glossary

| Term | Definition | Rejected synonym |
| --- | --- | --- |
| first reachable check | The earliest stored check of a deployment with `reachable = true`. | went live |
| start-up grace | 15 minutes from a deployment's first stored check, during which a deployment that never answered opens no signal. | warm-up |

## Invariants

- A deployment that answered once and then stops answering is reported exactly as before: downtime counted, signal opened on the first failed check.
- A deployment that never answers is still reported, after the start-up grace.
- The probe still uses `AUTHARIE_PROBE_VIA` when it is set (local stack).

## Changes

A. DNS as soon as the data plane is up (`autharie-api`):

- On a heartbeat from a data plane, the control plane reconciles the DNS records of that plane's deployments, once per data plane per control plane process (an in-memory set). Herald's first heartbeat comes right after the bootstrap, before the operator has started the deployment.
- A plane whose deployments did not all get a record (address still unknown, provider error) is not marked done: a heartbeat at least 30 s later tries again.
- The 5-minute sweep stays.

B. The probe connects to the data plane (`autharie-api/src/deployment_reachability.rs`):

- Without `via`, each deployment is probed at its data plane's `gateway_address`: an IP is used as is, a hostname is resolved by the control plane. The URL keeps the deployment's hostname, so TLS (SNI, certificate check) and `Host` are unchanged.
- A data plane with no address, or an address that does not resolve, falls back to public DNS for that deployment, as today.

C. Availability starts at the first reachable check (domain, postgres, api):

- Availability (24h, 7d, 30d and the 90-day history) ignores every check older than the deployment's first reachable check. A deployment with no reachable check has no availability (`None`), not 0 %.
- On a failed check, the `deployment.unreachable` signal opens only if the deployment has a reachable check, or its first stored check is older than the start-up grace.
- Checks are still all stored.

D. Infra, by hand: the `*.autharie.fr` wildcard TTL at OVH goes from 3600 to 60 s. Not in code.

## Out of scope

- Ordering `successful` after the DNS write.
- Removing the wildcard.
- Rewriting the history of deployments created before this change.

## Acceptance

- `@spec-firstmin-1` Scenario: a first heartbeat from a data plane whose address is known. Then the DNS record of each of its deployments is upserted.
- `@spec-firstmin-2` Scenario: a second heartbeat from the same data plane, the first one having published every record. Then no DNS call is made.
- `@spec-firstmin-3` Scenario: a heartbeat from a data plane with no address. Then no DNS call is made, a heartbeat 3 s later makes none either, and a heartbeat 30 s later tries again.
- `@spec-firstmin-4` Scenario: probe settings without `via` and a deployment whose data plane address is `203.0.113.10`. Then the probe connects to `203.0.113.10:443` with the URL `https://<name>.<zone>/<health path>`.
- `@spec-firstmin-5` Scenario: a data plane address that is a hostname. Then the probe connects to the addresses that hostname resolves to.
- `@spec-firstmin-6` Scenario: a data plane with no address. Then the deployment is probed through public DNS.
- `@spec-firstmin-7` Scenario: checks `false, false, true, true` 60 s apart. Then availability is 100 %.
- `@spec-firstmin-8` Scenario: checks `true, false, true`. Then availability counts the failed check as downtime, as before.
- `@spec-firstmin-9` Scenario: only failed checks. Then availability is `None`.
- `@spec-firstmin-10` Scenario: a failed check, no reachable check, first check 5 minutes old. Then no signal is opened.
- `@spec-firstmin-11` Scenario: a failed check, no reachable check, first check 16 minutes old. Then the `deployment.unreachable` signal is opened.
- `@spec-firstmin-12` Scenario: a failed check after a reachable one. Then the signal is opened.

## Risks

| Item | Owner |
| --- | --- |
| Probing the data plane address no longer sees a broken DNS record. The DNS sweep logs its failures; a DNS check of its own is a later change. | accepted |
| Several control plane replicas each keep their own set: each publishes once per plane, an upsert that changes nothing makes no write. | accepted |

## Verify (exit)

```
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
make test-integration
make openapi (no change expected)
```
