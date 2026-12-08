# IAM application operations

Size: L. Spans API, genesis (data plane relay), operator and console.

The console's "New application" sheet only wrote to an in-memory mock, and an application
could be listed and read but not created, edited or deleted. This spec adds three write
operations to the IAM channel (ADR 0015) next to `applications.list` and `applications.get`.

## Contract (frozen)

Operation body, the same in the API request, the Genesis payload and the operator. Unknown
fields are refused at the API (`deny_unknown_fields`).

| `type` | parameters | access | answer (sealed JSON) |
|---|---|---|---|
| `applications.create` | `name`, `kind`, `client_id`, `redirect_uris?`, `web_origins?` | write | `{ id, client_id, client_secret? }` |
| `applications.update` | `id`, `name?`, `enabled?`, `redirect_uris?`, `web_origins?` | write | `{ id }` |
| `applications.delete` | `id` | write | `{ id }` |

- `name`: required on create, 1 to 100 characters after trim, no control characters.
- `kind`: `spa`, `native`, `web` or `m2m`.
- `client_id`: required, chosen by the caller, `[a-z0-9][a-z0-9_-]{0,62}`. The API never derives
  one: an absent or invalid `client_id` is a 400 at the API and refused by the domain, so the
  operation the operator receives always carries one.
- `redirect_uris`: at most 10, each at most 2048 characters, no fragment, no control character,
  an absolute URI (`https://`, `http://localhost` or loopback, or a custom scheme for `native`).
  Optional for `spa`, `native` and `web` (an application with none cannot sign anyone in until
  some are added with `update`); refused when non-empty for `m2m`.
- `web_origins`: at most 10, each `scheme://host[:port]` with nothing after, refused for `m2m`.
- `update`: at least one of `name`, `enabled`, `redirect_uris`, `web_origins`. A list replaces
  the whole set. The `kind` and the `client_id` never change.
- `id`: the FerrisKey client uuid, as `applications.get`.

Kind to FerrisKey client:

| kind | `client_type` | `public_client` | `service_account_enabled` | `require_pkce` | `direct_access_grants_enabled` |
|---|---|---|---|---|---|
| `spa` | `public` | true | false | true | false |
| `native` | `public` | false | false | true | false |
| `web` | `confidential` | false | false | false | false |
| `m2m` | `confidential` | false | true | false | false |

All three work in any realm. Writes need MANAGE_INSTANCES (driven by
`IamOperationKind::access`). Parameters and results are never audited or logged.
`client_secret` is sealed in the answer, shown once, and redacted by `Debug`.

Database: a migration widens `iam_requests_operation_check` with the three operation names.
`IamOperationKind::as_str` values are exactly the `type` strings above.

## Operator to FerrisKey

Paths are under `/realms/{realm}/clients`; the realm and every id go through `segment()`.

- create: `POST /clients` `{ name, client_id, client_type, public_client, enabled: true,
  service_account_enabled, require_pkce, direct_access_grants_enabled }` (the client).
  A 409 (client_id taken) is read back with `GET /clients?search=<client_id>`; the client whose
  `client_id` matches exactly is reused (a re-run) only if its `name` equals the requested name
  and its `created_at` is within the last 10 minutes of the operator's clock (injected, so tests
  are deterministic). Otherwise the request is `Rejected` with "this client ID is already used by
  another application". With no exact match it is `Rejected` too.
  Then `POST /clients/{id}/redirects` `{ value, enabled: true }` and
  `POST /clients/{id}/web-origins` for each missing entry. Then, for a confidential client only,
  `GET /clients/{id}/client-secret` for `client_secret`.
- update: `PATCH /clients/{id}` `{ name?, enabled? }` when either is present. For a list,
  read the current set (`GET /redirects`, `GET /web-origins`), `POST` what is missing,
  `DELETE /redirects/{uri_id}` and `DELETE /web-origins/{origin_id}` what is gone.
- delete: read `GET /clients/{id}` first; a `system` client is `Rejected`
  ("this application is managed by Autharie and cannot be deleted"). Otherwise `DELETE /clients/{id}`.
- A FerrisKey 404 is `IamError::rejected("the realm or the application was not found")`.
  5xx, 408, 429 and connection failures are `Retry`, like every other operation.

## Business applications

FerrisKey creates clients itself when it bootstraps a realm. They are not business applications
and the console must not list or change them. FerrisKey has no reliable flag (`master-realm` is
`system`, `admin-cli` and `security-admin-console` are plain public clients, and every
`registration_source` is `admin`), so the operator applies one explicit rule, `is_built_in(realm,
client)`. A client is built-in when:

- its `client_type` is `system`, or
- its `client_id` is `admin-cli`, `ferriskey-account`, `security-admin-console` or
  `ferriskey-admin`, or
- its `client_id` is `<realm>-realm` for the realm of the operation (`master-realm` is built-in in
  `master` and an ordinary client in `acme`).

Effects:

- `applications.list` drops built-in clients from each FerrisKey page before mapping. Search is
  unchanged. A page can therefore hold fewer than `limit` items, even none while `next_page` is
  set: `next_page` is FerrisKey's, kept as is, and the caller keeps paging.
- `applications.delete` refuses a built-in client ("this application is managed by Autharie and
  cannot be deleted").
- `applications.update` refuses a built-in client ("this application is managed by Autharie and
  cannot be edited") and `applications.reveal_secret` too ("this application is managed by
  Autharie and cannot reveal its secret"). The console never offers either; this is a safety net.
  Both read the client first, as they already did.
- `applications.get` of a built-in client stays allowed, for direct links.

## Out of scope

- Rotating a client secret: FerrisKey has no endpoint for it (only `GET /client-secret`).
  It needs one in FerrisKey first.
- The `mcp` kind (MCP servers have their own channel), SAML, scopes, consent, token lifetimes,
  post-logout redirects, token-exchange policies.
- Users, realms and the read operations.

## Acceptance

1. `applications.create`, `.update` and `.delete` bodies are accepted by the API; an unknown
   field, a `kind` outside the four, a name over 100 characters, a malformed redirect URI or
   web origin, redirect URIs on an `m2m`, an empty `update` and an
   `id` that is not a uuid are each refused with a 400.
2. Each body round-trips API to `IamActionPayload` to Genesis to the operator `IamOperation`,
   the `client_id` included.
3. `create` and `update` and `delete` are writes; list and get stay reads.
4. The operator makes exactly the FerrisKey calls above and answers the exact shapes above.
5. Running `create` twice for the same `client_id` and name within 10 minutes leaves one client and
   one set of redirects; a taken `client_id` with another name, or older than 10 minutes, is refused.
6. `update` with `redirect_uris` posts the missing ones and deletes the extra ones only.
7. `delete` of a `system` client is refused.
8. No result `Debug` or log line contains a client secret.
9. The console creates, edits and deletes an application and shows the client secret once.
10. `is_built_in` holds for `system` clients, the four named clients and `<realm>-realm` of the
    operation's own realm only: `master-realm` is built-in in `master`, not in `acme`.
11. `delete` of a built-in client is refused after the read, with no `DELETE`.
12. `update` of a built-in client is refused after the read, with no write.
13. `reveal_secret` of a built-in client is refused, with no `client-secret` call.
14. `list` of a master realm holding `admin-cli`, `master-realm`, `security-admin-console` and one
    business application answers only the business application, with FerrisKey's `next_page`.
