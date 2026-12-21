# Archives on clusters the platform builds

Spec id: `dparch`. Acceptance tags are `@spec-dparch-<n>`.

## Goal

A deployment on a cluster the platform built (Launch, Starter) starts and archives to the installation's object store, like a deployment on the free data plane.

## Context

- The control plane writes an `archive` section, with a destination under its bucket, into every deployment it sends (`application/deployment/mod.rs:121`). The operator refuses to reconcile an instance that has an archive destination when its data plane has no object store: `Operator is misconfigured: instance … archives to s3://… and this data plane has no object store credentials`. Nothing is created and the deployment never starts.
- The data plane chart archives only when `objectStore.enabled`, with `endpoint`, `region` and a secret named by `objectStore.credentialsSecret` holding `ACCESS_KEY_ID` and `ACCESS_SECRET_KEY`. The chart does not create that secret.
- The bootstrap (`infrastructure/bootstrap/bootstrapper.rs`, `values`) passes the data plane id, the control plane URL and auth, the broker password and the image. Nothing about the object store. Seen on 2026-12-13 on cluster `01a26d57…`: deployment `test1` stuck with that error.
- Production archives to a RustFS inside the control plane cluster, which a remote cluster cannot reach.

Decisions taken on 2026-12-13:

- One object store for the whole installation: the existing Scaleway Object Storage bucket `autharie-backups`, in the Scaleway project `beta`. The control plane, the free data plane and every cluster the platform builds use it.
- One shared archive key. The control plane already holds it (`OBJECT_STORE_*`); the bootstrap copies it into each cluster the platform builds. Customers have no Kubernetes access to those clusters. A key per cluster is a later issue.
- Customer cloud clusters, which run in the customer's account, do not receive the key. Their archives are a separate issue.

## Invariants

- A cluster built for `ProvisionTarget::Platform` is installed with `objectStore.enabled: true`, the control plane's endpoint, region and credentials. [unit test on the values]
- A customer cloud cluster never receives the object store credentials. [unit test]
- When the control plane has archiving disabled (empty bucket), no cluster receives an object store. [unit test]
- A platform build whose cluster could not reach the object store is refused before the provider creates anything: no endpoint, or one that only resolves inside the control plane's cluster. [unit test on the bootstrapper and on both provisioners]
- The credentials never appear in a log line or an error. [test, as the existing bootstrap secrets]

## Design

- Chart `autharie-dataplane`: `objectStore.credentials.accessKeyId` and `objectStore.credentials.secretAccessKey`, empty by default. When both are set, the chart creates the secret named `objectStore.credentialsSecret` with `ACCESS_KEY_ID` and `ACCESS_SECRET_KEY`. When they are empty, the chart expects the secret to exist, as today. Chart version bumped.
- `HelmConfig` (or the bootstrap's own settings) gains `archives: Option<ArchiveStore { endpoint, region, access_key_id, secret_access_key }>`, built in `apps/control-plane` from `ObjectStoreArgs` when the bucket is not empty. Secrets wrapped like the existing ones (`Zeroizing`/redacted `Debug`).
- `values(...)` adds `objectStore: { enabled, endpoint, region, credentials }` when the request's target is a platform build and `archives` is set.

## Out of scope

- A key per cluster, bucket policies by prefix.
- Archives for customer cloud clusters.
- Migrating clusters already built: `01a26d57…` is fixed by an operator (Operations, step 7) or rebuilt.

## Acceptance

- `@spec-dparch-1` Scenario: a platform build with archives configured. Then the values have `objectStore.enabled: true`, the endpoint, the region and both credentials.
- `@spec-dparch-2` Scenario: a customer cloud build with archives configured. Then the values have no `objectStore`.
- `@spec-dparch-3` Scenario: archives disabled (empty bucket). Then no build gets `objectStore`.
- `@spec-dparch-4` Scenario: `helm template` with both credentials set renders a secret named `autharie-object-store` with `ACCESS_KEY_ID` and `ACCESS_SECRET_KEY`. Without them, no secret is rendered.
- `@spec-dparch-5` Scenario: a bootstrap failure. Then no log line or error carries the secret access key.
- `@spec-dparch-6` Scenario: archives configured with an internal endpoint, or none. Then a platform build is refused with a reason, and a customer cloud build is not.
- `@spec-dparch-7` Scenario: the bootstrapper refuses a target. Then neither provisioner calls its provider.

## Operations (production, by Nathael)

1. Scaleway console, project `beta`: read the region of the bucket `autharie-backups`. The endpoint is `https://s3.<region>.scw.cloud`. Note what the bucket already holds, so the copy in step 3 can be told apart.
2. IAM: an application `autharie-archives` with `ObjectStorageFullAccess` scoped to the project `beta`, and an API key for it with `beta` as its default Object Storage project.
3. Copy the existing archives from RustFS to the Scaleway bucket, once, with `rclone copy` (source: the RustFS bucket `autharie-backups`, destination: the Scaleway bucket `autharie-backups`). Check that the copied object count matches the source.
4. infra PR: control plane `objectStore.endpoint: https://s3.<region>.scw.cloud`, `region: <region>`, `bucket: autharie-backups`, `existingSecret` pointing at a secret with the new key. Free data plane values: `objectStore.enabled: true` with the same endpoint, region and a secret with the same key.
5. Tag a data plane release `v0.0.6` once this is merged, so the published chart has the secret template, and set `dataplane.chartVersion: "0.0.6"` in the infra values. Production installs the published chart `0.0.5`, which has no secret template: with `objectStore.enabled` and no secret, the operator pod cannot start, `helm --wait` times out and the build is rolled back.
6. Deploy the control plane with this change, then rebuild or retry the stuck deployments.
7. For a cluster already built, `helm upgrade --reuse-values` the data plane release with the `objectStore` values. This writes to the cluster.

## Risks

| Item | Owner |
| --- | --- |
| The instances ask for `encryption: AES256` (server side encryption). Not verified that Scaleway Object Storage accepts that header. Check with one archive before switching. | Nathael |
| Until step 4, the control plane endpoint is the RustFS inside its own cluster: a cluster built in between could not reach it. | the build is refused, so no Dev, Starter or Launch cluster can be created until then |
| Every platform cluster holds a key that can read every archive in the bucket. | accepted until the per-cluster key issue |

## Verify (exit)

```
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
helm lint charts/autharie-dataplane
helm template charts/autharie-dataplane --set objectStore.enabled=true --set objectStore.credentials.accessKeyId=a --set objectStore.credentials.secretAccessKey=b
```
