# IAM user operations

The console (`console/src/api/identity.api.ts`, `console/src/domain/identity/adapters/iam-result.ts`)
already sends eight `users.*` operations through `POST .../iam/requests`. The control plane, Genesis
and the operator only know five operations, so the Users page fails with
`unknown variant users.list`. This spec adds the eight.

## Contract (frozen)

Operation body, same in the API request, the Genesis payload and the operator. Unknown fields are
refused at the API (`deny_unknown_fields`).

| `type` | parameters | access | answer (sealed JSON) |
|---|---|---|---|
| `users.list` | `page?` (>=1), `limit?` (1..50, default 25), `search?` | read | `{ items: [UserSummary], next_page? }` |
| `users.get` | `id` (uuid) | read | `UserSummary` + `required_actions: [string]`, `sessions: [Session]` |
| `users.create` | `email`, `firstname?`, `lastname?` | write | `{ id, username, temporary_password }` |
| `users.set_enabled` | `id`, `enabled` (bool) | write | `{ id }` |
| `users.reset_password` | `id` | write | `{ id, temporary_password }` |
| `users.unlock` | `id` | write | `{ id }` |
| `users.revoke_sessions` | `id` | write | `{ id, revoked }` (integer >= 0) |
| `users.delete` | `id` | write | `{ id }` |

`UserSummary` = `{ id, username, email, firstname, lastname, enabled, email_verified, created_at }`.
Every field is present; FerrisKey nulls become `""`, `enabled` and `email_verified` are booleans.
`Session` = `{ id, ip_address, user_agent, created_at, last_seen_at }`, all strings (null becomes `""`).

All eight work in any realm. Reads need VIEW_INSTANCES, writes MANAGE_INSTANCES (same rule as the
existing operations, driven by `IamOperationKind::access`). None needs the requester's email.
Parameters and results are never audited. `temporary_password` is never logged: `Debug` redacts it.

Database: migration `20261207000001_iam_requests_user_operations` already widens the CHECK.
`IamOperationKind::as_str` values are exactly the `type` strings above
(`users.list`, `users.get`, `users.create`, `users.set_enabled`, `users.reset_password`,
`users.unlock`, `users.revoke_sessions`, `users.delete`).

## Operator -> FerrisKey

All paths are under `/realms/{realm}/users`; `realm` and ids go through `segment()`.

- list: `GET /users?page&limit&order_by=created_at&order=desc[&search]`; body `{data:[User], metadata:{next_page}}`.
- get: `GET /users/{id}` (`{data: User}`) then `GET /users/{id}/sessions?limit=50` (`{data:[UserSessionDto], metadata}`).
  `required_actions` comes from the user.
- create: `POST /users` `{username: email, email, email_verified: false, firstname?, lastname?}` (`{data: User}`), then
  `PUT /users/{id}/reset-password` `{value, temporary: true, credential_type: "password"}`.
  Reuse the password generator of `ferriskey_admin_user`.
- set_enabled: `PUT /users/{id}` `{enabled}`.
- reset_password: `PUT /users/{id}/reset-password` as above with a new password.
- unlock: `POST /users/{id}/unlock` (204).
- revoke_sessions: list sessions (page through, bounded), `DELETE /users/{id}/sessions/{session_id}` each; `revoked` = count deleted.
- delete: `DELETE /users/{id}`.
- A FerrisKey 404 is `IamError::rejected("the realm or the user was not found")`.

## Acceptance

1. A body `{"type":"users.list"}` is accepted by the API and defaults to page 1, limit 25.
2. Each of the eight bodies round-trips API -> `IamActionPayload` -> Genesis -> operator `IamOperation`.
3. A `users.*` body with an unknown field, a limit of 51 or an id that is not a uuid is refused at the API.
4. `users.list` and `users.get` are reads; the six others are writes.
5. The operator maps each operation to the FerrisKey calls above and answers the exact shapes above.
6. No result `Debug` or log line contains a temporary password.
