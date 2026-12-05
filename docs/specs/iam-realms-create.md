# IAM channel: `realms.create`

Size: M. Spans API, genesis (data plane relay), operator and console.

## Problem

The console's "New realm" sheet only writes to an in-memory mock. No operation of the
IAM channel creates a realm, so nothing exists in FerrisKey and the new realm page never
loads.

## Contract

Request, `POST /organisations/{org}/deployments/{dep}/iam/requests`:

```json
{ "realm": "master",
  "operation": { "type": "realms.create", "name": "partners", "display_name": "Acme Santé partners" },
  "sealing_key": { ... } }
```

- `name`: required, `IamRealm` rules (1 to 100 letters, digits, `-`, `_`; same type as `realm`).
- `display_name`: optional, trimmed, 1 to 100 characters, no control characters. Blank means none.
- `realm` must be `master` (the admin realm), like `admin_access.issue`.

Action payload to the data plane, `operation`:
`{ "type": "realms.create", "name": "...", "display_name": "..." }` (`display_name` omitted when none).

Sealed answer (JSON in the envelope): `{ "name": "partners", "id": "<FerrisKey realm id>" }`.

Operator, against FerrisKey: `POST /realms {name}` then, only when a display name was
given, `PUT /realms/{name} {name, display_name}`. A realm that already exists answers
409 in FerrisKey and is reported `Rejected` ("a realm named X already exists").

## Invariants

- Only `master` may carry the operation; any other realm is a 400.
- The control plane refuses a `name` already in the deployment's known realms (400).
- The name is validated by type (`IamRealm`) before anything is recorded; the display
  name by its own newtype. No raw string reaches a FerrisKey path.
- Parameters are never audited or logged (same rule as every operation); `name` and
  `display_name` are redacted in `Debug` of the operator-side types.
- Needs `MANAGE_INSTANCES` (write access), like `admin_access.issue`.
- No new realm is copied from another ("Start from"): out of scope, the realm is empty.

## Out of scope

Deleting or renaming a realm; copying branding, methods or roles from another realm;
creating a realm on a non-FerrisKey deployment (409 as today).

## Acceptance

- R1. `realms.create` with a valid name is accepted (202) on `master`; the recorded
  action carries `{type, name, display_name?}`.
- R2. On a realm other than `master` it is a 400.
- R3. A name outside `IamRealm` rules, or a display name of 101 characters, with a
  control character, or an unknown field, is a 400; a blank display name is none.
- R4. A name already known on the deployment is a 400 before any request is stored.
- R5. A caller without MANAGE_INSTANCES is refused (403), same as `admin_access.issue`.
- R6. The database accepts the operation name (`every_operation_kind_can_be_stored`).
- R7. The data plane relay (genesis) and the operator both read the operation from the
  action payload and keep `name`/`display_name`.
- R8. The operator creates the realm with `POST /realms`, sets the display name with a
  `PUT` only when given, and seals `{name, id}`.
- R9. A 409 from FerrisKey becomes `Rejected: a realm named X already exists`; a 5xx or
  a network error stays `Retry`.
- R10. The channel test shows the operation going control plane → genesis → operator.
- R11. Console: "New realm" asks `realms.create` through the IAM channel, waits for the
  answer, then opens the realm; an error is shown in the sheet and nothing is added
  locally. The mock `createRealm` is removed. "Start from" is removed from the sheet.
- R12. Console: the realm list refreshes after creation (the realm shows once the operator
  has reported it; the console retries the list a few times).

## Verify (exit)

```
cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings
cargo test -p autharie-domain -p autharie-api -p autharie-operator-core -p genesis-core
cargo test -p autharie-e2e --test iam_channel
cd ../console && pnpm test && pnpm build   # with /opt/homebrew/bin in PATH
```
