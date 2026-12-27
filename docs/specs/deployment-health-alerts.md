# Deployment health alerts

Spec id: `dhalert`. Acceptance tags are `@spec-dhalert-<n>`.

## Goal

The team hears about a broken deployment in Discord within minutes, and hears about the slow failures (archiving, disk, crash loops, certificates) before they become an outage.

## Context

- The control plane already opens and closes `signals` (`libs/autharie-domain/src/signals/mod.rs:41`): `deployment.unreachable`, `dataplane.heartbeat_stale`, `backup.missing`, `backup.failed`, `drill.overdue`, `action.stuck`. One open signal per `dedup_key` (partial unique index). They reach nobody: the only reader is `GET /platform/signals`.
- Incident of 2026-12-18/19 on staging, demo deployment `1a844bbd…` (cluster `gnw4zv`): WAL archiving failed from 15:53 on the 18th (wrong object store region), the 5Gi volume filled in about 25 h, Postgres stopped on the 19th at 17:19. `deployment.unreachable` opened at 17:20 and closed at 22:42. Nobody saw it. Nothing in the data plane looked at the archiving condition. Issue #126.
- The data plane reports to the control plane through Genesis (IdentityInstance watch, `status_watcher.rs:300`, `running` or `failed` only), the Iggy bus, and Herald over HTTP (`ControlPlaneRepository`, `herald-core/src/domain/ports.rs:37`).
- The control plane has no outbound notification. The support webhook outbox (`support_worker.rs`, `support_outbox`, `GuardedClient` from `autharie-egress`) is the pattern to copy.
- Our own platform (control plane, its clusters) is watched by FerrisTrace. This spec covers customer deployments only.

Decisions taken on 2026-12-20:

- Two pull requests. Part 1: Discord notification of signals. Part 2: four health checks from the data plane, reported as new signal kinds.
- Every signal kind posts on open and on close. Only `deployment.unreachable` and `dataplane.heartbeat_stale` ping: the role `DISCORD_SIGNALS_ROLE_ID` when set, `@here` otherwise.
- A plain text channel, one message on open, one on close. No forum thread.
- First checks: WAL archiving failing, database disk above 80 %, pods in CrashLoopBackOff, TLS certificate close to expiry.

## Glossary

- **Signal notification**: one Discord message for one signal transition (opened or closed). Rejected: alert (FerrisTrace term), incident (signals are not incidents, see the migration comment).
- **Paging kind**: a signal kind whose notification pings the role, or `@here`.
- **Health finding**: one problem the data plane observes on a deployment at a point in time. Rejected: check result.

## Part 1: Discord notification of signals

### Invariants

- A signal transition produces exactly one notification event, in the same transaction as the transition. Refreshing an open signal (`last_seen_at`) produces none. Closing a signal that is not open produces none. [test, integration]
- A close is never posted before the open of the same signal. A close whose open was not posted is not posted either. [test, integration]
- An event older than one hour when it comes up for delivery is marked `expired` and not posted. This covers a long outage of the control plane and turning the webhook on later. [test]
- Customer text (deployment name, hostname, inside the signal message) can never ping anyone: every `@` it contains is neutralised before posting, and `allowed_mentions` only allows `everyone` on a paging kind. [test]
- Which kinds page is decided by `SignalKind::pages()`, an exhaustive match. [type]
- The webhook URL carries a token: never in a log line, an error or a `Debug` output. [test]
- Signals open before the migration produce no event. [test, integration]
- Without `DISCORD_SIGNALS_WEBHOOK_URL`, the worker does not run and signals behave as today. [test]

### Out of scope

- Forum threads, acknowledgement, ownership, escalation, phone paging.
- A link to the backoffice in the message.
- Notifying customers.
- Severity on the signal itself. Paging is a property of the kind.

### Design

- Migration: table `signal_notifications` (`id`, `signal_id` FK, `transition` `opened|closed`, `state` `pending|sent|expired`, `attempts`, `next_attempt_at`, `last_error`, `created_at`). Partial index on `next_attempt_at` where pending. One row per `(signal_id, transition)`, by a unique constraint.
- Adapter `signal_repository.rs`: `write` becomes a CTE that inserts the event only when the upsert inserted (`RETURNING (xmax = 0)`). `close` inserts the `closed` event from `UPDATE … RETURNING id`. The `SignalRepository` port does not change.
- Domain: `SignalKind::pages() -> bool`. `SignalNotification` and a `SignalNotificationRepository` port (`expire_older_than`, `claim_due`, `mark_sent`, `reschedule`), generic like the other ports. `claim_due` takes `FOR UPDATE SKIP LOCKED` and skips a close whose open is still pending. There is no `failed` state: retries stop when the event expires.
- Delivery: `libs/autharie-api/src/signal_notifier.rs`, `DiscordNotifier` on a `GuardedClient` (HTTPS only). It sends with a plain `send()`, not `send_traced`: the traced span records `url.path`, and a Discord webhook path holds the token. Body: `content` (at most 2000 characters, truncated), `username` = `DISCORD_SIGNALS_USERNAME` (default `Autharie`, set to `Autharie staging` on staging), `allowed_mentions`.
- Message on open: the role or `@here` if paging, then `🔴 OPEN · <kind> · <signal message> · since <opened_at UTC>`. On close: `✅ CLOSED · <kind> · <signal message> · open for <duration>`. Every `@` from the signal message gets a zero-width space after it.
- Worker `signal_notifier_worker.rs`, every 15 s, spawned from `main.rs` next to the other probes. The notifier is built in `main.rs` and handed to the worker, not stored in `AppState`. 2xx marks `sent`. 429 reschedules after `retry_after`. Another failure reschedules after 15 s × 2^attempts, capped at 5 min. An event reaching one hour of age is expired.
- Args: `DiscordSignalsArgs { webhook_url: Option<String>, username, role_id: Option<String> }` with a redacted `Debug`, flattened into the root `Args` like `SupportArgs`.
- Chart `autharie-control-plane`: `discordSignals.existingSecret`, `existingSecretWebhookUrlKey` (default `webhook-url`) and `username`. The secret is created by a human on each environment.

### Acceptance

- `@spec-dhalert-1` Scenario: a probe opens a signal, then writes it again. Then one `opened` event exists for it.
- `@spec-dhalert-2` Scenario: an open signal is closed, then closed again. Then one `closed` event exists for it.
- `@spec-dhalert-3` Scenario: an `opened` event for `deployment.unreachable` is delivered. Then the body starts with `@here` and `allowed_mentions.parse` is `["everyone"]`.
- `@spec-dhalert-4` Scenario: an `opened` event for `backup.failed` is delivered. Then the body has no `@here` and `allowed_mentions.parse` is `[]`.
- `@spec-dhalert-5` Scenario: a deployment named `@everyone` goes unreachable. Then the posted text contains no `@everyone` that Discord would resolve.
- `@spec-dhalert-6` Scenario: the open and the close of one signal are both pending, and the open fails to post. Then the close is not claimed.
- `@spec-dhalert-7` Scenario: Discord answers 429 with `retry_after: 2`. Then the event stays `pending` with `next_attempt_at` at least 2 s later.
- `@spec-dhalert-8` Scenario: an event created 61 minutes ago comes up. Then it is `expired`, nothing is posted, and its close is expired too.
- `@spec-dhalert-9` Scenario: the webhook rejects the call with an error. Then neither the log line nor `last_error` contains the webhook URL.
- `@spec-dhalert-10` Scenario: the migration runs on a database with an open signal. Then no event exists for it.
- `@spec-dhalert-17` Scenario: `DISCORD_SIGNALS_ROLE_ID` is set and an `opened` event for `dataplane.heartbeat_stale` is delivered. Then the body starts with that role's mention and `allowed_mentions` holds that role only.

## Part 2: health findings from the data plane

### Invariants

- The data plane reports the full set of current findings for a deployment, not deltas. A kind missing from a report closes its signal. [test]
- A data plane can only report findings on its own deployments. [test, as the outcome route]
- Silence closes nothing: a data plane that stops reporting leaves its findings open, and `dataplane.heartbeat_stale` says why. [test]
- Thresholds live in the operator, which knows the timings. The control plane opens and closes, nothing more. [design]

### Out of scope

- Fixing anything automatically (resize, restart).
- Showing findings to customers.
- Findings on the shared database mode.
- Metrics history of disk usage.

### Design

- New signal kinds: `deployment.archiving_failing`, `deployment.disk_pressure`, `deployment.crash_looping`, `deployment.certificate_expiring`. None of them pages. Dedup key `deployment-<kind>-<deployment id>`.
- Operator, in the steady requeue (60 s), writes one condition each on the IdentityInstance status, keeping `lastTransitionTime` like the shared database condition (`service.rs:23`):
  - `ArchivingHealthy=False` when the CNPG Cluster has `ContinuousArchiving=False` since more than 15 min.
  - `DiskPressure=True` when the database volume is at 80 % or more; back to `False` under 75 %.
  - `PodsHealthy=False` when a container of the deployment's pods waits with reason `CrashLoopBackOff`.
  - `CertificateValid=False` when the deployment's certificate expires in less than 7 days.
- Genesis adds the findings (kind, since, message) to what `status_watcher` sends, on change and with the 300 s resend.
- Herald sends them to a new route `PUT /dataplanes/{id}/deployments/{deployment_id}/health` with the full set.
- The control plane checks ownership, then opens each reported kind and closes each missing one.

### Acceptance

- `@spec-dhalert-11` Scenario: the CNPG Cluster has `ContinuousArchiving=False` for 16 min. Then the condition `ArchivingHealthy` is `False` and the control plane has an open `deployment.archiving_failing` signal. Back to `True`: the signal closes.
- `@spec-dhalert-12` Scenario: the database volume is at 82 %. Then `deployment.disk_pressure` is open. At 78 % it stays open. At 74 % it closes.
- `@spec-dhalert-13` Scenario: the API container waits with `CrashLoopBackOff`. Then `deployment.crash_looping` is open. It closes when no container waits with that reason.
- `@spec-dhalert-14` Scenario: the certificate expires in 6 days. Then `deployment.certificate_expiring` is open.
- `@spec-dhalert-15` Scenario: a health report for a deployment of another data plane. Then the control plane refuses it and opens nothing.
- `@spec-dhalert-16` Scenario: a report without `disk_pressure` while that signal is open. Then it closes.

## Workstreams

| Name | Mission | Depends on | Files |
| --- | --- | --- | --- |
| P1-store | Migration, adapter CTEs, notification repository | none | `libs/autharie-core/migrations/`, `libs/autharie-postgres/src/signals/` |
| P1-notify | `pages()`, Discord body, worker, args | P1-store port | `libs/autharie-domain/src/signals/`, `libs/autharie-api/src/signal_notifier*.rs`, `args.rs`, `apps/control-plane/src/main.rs` |
| P1-chart | Chart values and secret reference | P1-notify args | `charts/autharie-control-plane/` |
| P2-operator | The four conditions | Part 1 merged | `libs/autharie-operator-core/`, `charts/autharie-dataplane/templates/rbac.yaml` |
| P2-transport | Genesis findings, Herald route client | P2-operator | `libs/genesis-core/`, `libs/herald-core/` |
| P2-control | Health route, new kinds | P2-transport contract | `libs/autharie-api/src/handlers/dataplanes/`, `libs/autharie-domain/src/signals/` |

## Risks / open questions

| Item | Owner |
| --- | --- |
| Source of the disk usage. The kubelet stats (`nodes/{node}/proxy/stats/summary`) give used and capacity per PVC (checked on `gnw4zv`), but need `nodes/proxy` cluster-wide, which is broad. The CNPG metrics endpoint (`:9187`) was not reachable through the API server proxy, so it is not yet known whether it exposes the volume usage. To settle before P2-operator, from inside a cluster. | Nathael |
| The operator needs read access to cert-manager `Certificate` objects to read `notAfter`. RBAC change, human review. | Nathael |
| A deployment flapping on `deployment.unreachable` posts two messages per flap. Accepted for now; the probe already waits for consecutive failures (`opens_unreachable_signal`). | accepted |
| The webhook secret on staging and production is created by hand. | Nathael |

## Verify (exit)

```
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
REQUIRE_DATABASE_URL=1 make test-integration
cargo sqlx prepare --workspace -- --all-targets
make openapi
helm lint charts/autharie-control-plane charts/autharie-dataplane
```

Amended: 2026-12-20 Part 1 as built: no `failed` state, port names, untraced delivery, chart keys.

Amended: 2026-12-21 Part 2, archiving check as built (#126):

- Operator: `ArchivingHealthy=False` with CloudNativePG's reason and message (cut at 512 characters) once `ContinuousArchiving=False` is older than 15 min. The condition is absent otherwise, never `True`. Only for an instance with `spec.backup` and its own cluster. A cluster that cannot be read keeps the last condition. `libs/autharie-operator-core/src/domain/identity_instance/wal_archiving.rs`.
- Transport: no Genesis change and no new route. Herald reads the condition on the IdentityInstance and adds `wal_archiving` (`{ state: healthy }` or `{ state: failing, reason, message }`) to each entry of `POST /dataplanes/{id}/instance-health`, sent every 60 s. An instance Herald cannot read sends no `wal_archiving`, which changes nothing.
- Control plane: `failing` opens `deployment.archiving_failing` (dedup key `deployment-archiving_failing-<deployment id>`), `healthy` closes it. An entry for a deployment of another data plane is skipped, like the readiness it travels with, rather than refused.
