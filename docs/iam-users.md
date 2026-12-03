# IAM operations on users

Extends ADR 0015. The Users tab of a deployment lists users (`users.list`, done) and now
reads one, creates, enables or disables, resets the password of, unlocks, signs out and
deletes them, through the same sealed channel. Every operation runs against the realm named
in the request.

## Decisions

- **No password travels toward the data plane.** An admin does not type one. The operator
  generates a temporary password (24 characters: letters, digits and at least one of `!@#$%^&*-_=+`, because FerrisKey's default password policy requires a special character; same generator as
  `admin_user.issue`), sets it with `temporary: true`, and returns it sealed to the browser,
  which shows it once. The user must change it at first sign-in.
- Reads need VIEW_INSTANCES, writes need MANAGE_INSTANCES (same rule as `admin_access.issue`).
- Parameters that are personal data (`email`, `username`, `firstname`, `lastname`, `search`,
  user ids) are never logged, never in `Debug`, never in the audit entry, and are removed from
  the stored payload once the action is published or failed, exactly like `search` today.
- The audit entry holds who, the operation type, the realm and the request id. Nothing else.
- Import CSV stays a mock.

## Operations (wire shape, identical in every layer)

`id` is a UUID. Unknown fields are refused (`deny_unknown_fields`) at the API.

| type | parameters | access | FerrisKey calls | sealed result |
|---|---|---|---|---|
| `users.get` | `id` | read | `GET /users/{id}`, `GET /users/{id}/sessions?limit=50` | `UserDetail` |
| `users.create` | `email` (required, 254 chars max, one `@`), `username` (optional, defaults to `email`, 1-100 chars), `firstname`, `lastname` (optional, 100 chars max) | write | `POST /users` (`email_verified:false`), then `PUT /users/{id}/reset-password` temporary | `{ id, username, temporary_password }` |
| `users.set_enabled` | `id`, `enabled` (bool) | write | `PUT /users/{id}` `{enabled}` | `{ id, enabled }` |
| `users.reset_password` | `id` | write | `PUT /users/{id}/reset-password` temporary | `{ id, temporary_password }` |
| `users.unlock` | `id` | write | `POST /users/{id}/unlock` | `{ id }` |
| `users.revoke_sessions` | `id` | write | `GET /users/{id}/sessions` (up to 4 pages of 50), `DELETE /users/{id}/sessions/{sid}` each | `{ id, revoked }` (count) |
| `users.delete` | `id` | write | `DELETE /users/{id}` | `{ id }` |

`UserDetail` = every `UserSummary` field of `users.list` (`id, username, email, firstname,
lastname, enabled, email_verified, created_at`; absent strings are `""`) plus
`required_actions: [string]` and `sessions: [{ id, ip_address, user_agent, created_at,
last_seen_at }]` (absent values are `""`).

FerrisKey answers a missing user with 404 (rejected: "the user was not found"), a duplicate
with 409 (rejected: "a user with this email or username already exists"), anything transient
as `Retry`. Paths are built with `segment()`; the realm and the user id never go through
string concatenation unchecked.

## Layers and owners

1. `autharie-domain` (`iam/operation.rs`, `iam/payload.rs`), `autharie-api`
   (`handlers/deployments/iam.rs`), `autharie-core` migration, `autharie-postgres` tests,
   `openapi.json` (`make openapi`).
2. `genesis-core` (`domain/entities/iam_payload.rs` and its handler tests).
3. `autharie-operator-core` (`domain/iam/{mod,result}.rs`, `infrastructure/ferriskey_iam.rs`,
   a new `infrastructure/ferriskey_users.rs`).
4. Console (`src/api/identity.api.ts`, identity adapters, Users page and sheets).

## Acceptance

Each line becomes a test next to the code it names.

1. Every new `type` parses at the API, is refused with unknown fields, with a malformed id, an
   empty or over-long `email`, an email without `@`, and an over-long name.
2. `users.get` is read, the other six are write (`IamOperationKind::access`).
3. A migration lets `iam_requests.operation` hold the six new names;
   `every_operation_kind_can_be_stored` passes.
4. The payload reaching genesis carries each operation with exactly its parameters.
5. Genesis refuses an unknown operation and keeps parameters out of every log line.
6. The operator builds the FerrisKey requests of the table above (method, path, query, body),
   and maps 404, 409 and 5xx as described.
7. `users.create` and `users.reset_password` seal a password of 24 characters holding an upper
   case letter, a lower case letter and a digit. The password is in no log line and no `Debug`.
8. A result the operator cannot read is refused as malformed, never partially returned.
9. `users.revoke_sessions` stops after 4 pages and reports how many it revoked.
10. Console: each action calls the endpoint, shows the temporary password once with a copy
    button, refreshes the list or the detail on success, and shows the error otherwise.
