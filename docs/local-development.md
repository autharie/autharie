# Running the control plane locally

## The short version

```bash
docker compose --profile ferriskey up -d   # Postgres, FerrisKey, OpenBao, RustFS, Quickwit, the control plane
make bootstrap-auth                        # the realm and its clients, in FerrisKey
```

The API answers on `localhost:7777`. Every step is idempotent: run it again
after a failure rather than starting from a clean machine.

The other parts run from their own repositories:

- the web console: github.com/autharie/console. `make bootstrap-auth` prints
  the values its `.env` needs;
- a data plane (Herald, Genesis, the operator) in a local k3d cluster, which
  pulls from this control plane at `host.k3d.internal`: the data plane
  repository.

## Identity

The control plane, Herald and the console all authenticate against the local
Ferriskey. The realm and its two clients are declared in
`deploy/ferriskey/terraform` and applied with:

```bash
docker compose --profile ferriskey up -d
make bootstrap-auth
```

It prints the issuer, the console's client id and Herald's client secret. Run it
again after changing the realm and it converges — Terraform is used here rather
than a script driving the API precisely because a second run has to be safe.

The secret is printed rather than written to a file: it belongs wherever you
keep secrets, not in the working tree.

> Herald's client secret comes back from an API call in the script rather than
> from `terraform output`. At provider v0.1.0 `ferriskey_client.secret` stores
> `***` — the mask the API returns in the client body — instead of the generated
> value. The output exists and starts working the day the provider does.

Both clients are for a throwaway stack. A shared Ferriskey should follow the
provider's [bootstrap guide][bootstrap]: a `terraform-runner` service account
with scoped roles, rather than the admin account.

[bootstrap]: https://registry.terraform.io/providers/ferriskey/ferriskey/latest/docs/guides/bootstrap

### If a port is taken

Every published port in `docker-compose.yaml` can be moved:

```bash
FERRISKEY_API_PORT=4334 AUTHARIE_POSTGRES_PORT=5434 docker compose --profile ferriskey up -d
FERRISKEY_URL=http://localhost:4334 make bootstrap-auth
```

## Object storage

Archives go to an S3 bucket. Locally that is RustFS, brought up with the rest of
the Compose side:

```bash
docker compose up -d rustfs
```

It publishes **9800** rather than 9000. Every object store in every other
project picks 9000, and a bucket answering there is very likely not this one;
inside the Compose network the container port is still 9000, so nothing else has
to know. Its console is on 9801.

RustFS speaks S3, so the adapter exercised here is the one that runs against
Scaleway later. There is no development-only path to diverge from production,
which is the reason for using it rather than a filesystem stub.

The control plane creates the bucket at startup if it is not there, and applies
the one rule every bucket this platform writes to must carry: parts of multipart
uploads that never completed are discarded after seven days. Without it, an
interrupted archive leaves parts that appear in no listing and are billed until
somebody goes looking with a tool that can see them.

An installation that cannot reach its store still starts. Backups stop,
authentication does not, and the logs say so on the first line. Setting
`OBJECT_STORE_BUCKET` to an empty string turns archiving off deliberately, which
is a different thing from a store being down and is logged differently.

### Pointing it somewhere else

Four variables, no code:

```bash
OBJECT_STORE_ENDPOINT=https://s3.fr-par.scw.cloud \
OBJECT_STORE_REGION=fr-par \
OBJECT_STORE_ACCESS_KEY=... \
OBJECT_STORE_SECRET_KEY=... \
  cargo run -p autharie-control-plane
```

`OBJECT_STORE_PATH_STYLE` is true by default, which is what every self hosted
store wants. AWS itself wants it false. Getting it wrong produces a DNS failure
naming the bucket, which reads like a permissions problem and is not one.

### Encryption

Objects are written asking the store to encrypt them, and data keys are wrapped
by the OpenBao beside it:

```bash
docker compose up -d openbao      # transit engine, dev mode, port 8200
```

What that protects and what it does not is
[its own page](./backup-encryption.md), because the difference between the two
mechanisms people call encryption at rest is the part customers ask about.

### The tests that need it

```bash
make test-objectstore
make test-keys
```

They skip loudly when `OBJECT_STORE_ENDPOINT` is unset rather than passing on
nothing, the same way the Postgres integration tests do.

## Search index for stored logs

```bash
docker compose up -d quickwit
```

Quickwit, on the same RustFS as above, in its own bucket
(`autharie-logs`). Reachable at `localhost:7280`, or `quickwit:7280` from
inside the Compose network. Nothing writes to it yet -- Herald's own side of
that is V1 of the logs chantier (#294) -- but the index naming convention,
the doc mapping and how to try the acceptance criterion for it by hand are
all on [their own page](./log-search-index.md).

## Creating a cluster in a customer cloud account

Registering a cloud account needs `CUSTOMER_CLOUD_ENABLED=true`. Creating a
cluster in it needs more: the Herald that is installed there pulls its work
from the control plane and gets its token from the realm, so both must be
reachable from the internet, and `localhost` is not. Set
`CUSTOMER_CLOUD_CONTROL_PLANE_URL` and `CUSTOMER_CLOUD_HERALD_ISSUER` to public
URLs for them before starting the control plane. A cluster created this way is
a real cluster in the account whose key you registered, and it is billed there.
