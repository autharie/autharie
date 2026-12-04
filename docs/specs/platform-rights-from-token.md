# Platform rights come from the token role

## Problem

Platform screens answer 403 to anyone who holds the realm role `autharie-operator` but has no row in `platform_operators`. The role is already parsed (`Identity::is_operator`) and nothing reads it.

## Decision

The realm role `autharie-operator` in the access token is the only source of platform rights. Holding it grants all four rights. There is no per-right role and no database table.

## Scope

- `PlatformPolicy` is implemented from the identity alone: operator role means every right, otherwise none.
- Remove `platform_operators` (new migration drops it), the operator repository, grant and revoke, the list-operators endpoint, the bootstrap operator, and the "nobody operates" startup warning.
- `GET /platform/me/rights` stays and answers from the token.
- Machine identities (data plane registration) must carry the role in their token.

## Acceptance

- A1. A user whose token has `autharie-operator` and no database row reads the estate, lists tenants and gets 200 on every platform endpoint that required a right.
- A2. A user without the role gets 403 `MissingPlatformRight` naming the right.
- A3. `GET /platform/me/rights` returns all four rights for a role holder and none otherwise.
- A4. The endpoints `GET/PUT/DELETE /platform/operators` no longer exist in `openapi.json`.
- A5. `AUTHARIE_BOOTSTRAP_OPERATOR` is no longer read; the chart no longer sets it.
- A6. A migration drops `platform_operators`; `fleet_audit_log` still records the acting subject.
- A7. Tests and e2e fixtures that granted rights through the repository now build identities carrying the role.
- A8. `cargo fmt --check`, `cargo clippy -D warnings` and `cargo test` pass.

## Out of scope

Console changes (Operators screen) are a separate PR on `autharie/console`.
