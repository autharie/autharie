# IAM application detail

Size: L. Spans API, genesis, operator and console. Builds on `docs/specs/iam-applications.md`.

The console's application page needs to read and change what FerrisKey holds for a client:
its sign-in rules, token lifetimes, redirect URIs (each can be switched off), post-logout
redirect URIs and web origins, and to read the client secret again. This extends
`applications.get` and `applications.update`, and adds `applications.reveal_secret`.

## Contract (frozen)

Same envelope as the other operations. Unknown fields are refused at the API.

### `applications.get`: richer answer

The answer keeps every field it has today except `redirect_uris`, which becomes a list of
objects, and adds:

| field | type | source |
|---|---|---|
| `redirect_uris` | `[{ id, value, enabled }]` | `GET /clients/{id}/redirects` |
| `post_logout_redirect_uris` | `[{ id, value, enabled }]` | `GET /clients/{id}/post-logout-redirects` |
| `web_origins` | `[{ id, value }]` | `GET /clients/{id}/web-origins` |
| `oauth_device_code_grant_enabled` | bool | client |
| `temporary_token_lifetime` | integer seconds, omitted when unset | client |
| `backchannel_logout_uri` | string, omitted when unset | client |
| `backchannel_logout_session_required` | bool | client |

`access_token_lifetime`, `refresh_token_lifetime`, `id_token_lifetime` stay, in seconds,
omitted when unset.

### `applications.update`: more fields

All optional, at least one required. A field absent is left as it is.

| field | type | rule |
|---|---|---|
| `name`, `enabled` | as today | |
| `consent_required` | bool | |
| `require_pkce` | bool | |
| `direct_access_grants_enabled` | bool | |
| `oauth_device_code_grant_enabled` | bool | |
| `access_token_lifetime`, `refresh_token_lifetime`, `id_token_lifetime`, `temporary_token_lifetime` | integer seconds 1..=2592000, or `null` to go back to the realm default | |
| `backchannel_logout_uri` | absolute `https://` URI (or `http://` on localhost/loopback), at most 2048 characters, or `null` to clear | |
| `backchannel_logout_session_required` | bool | |
| `redirect_uris` | `[{ value, enabled? }]`, `enabled` defaults to true | replaces the set, at most 10, URI rules of the create operation |
| `post_logout_redirect_uris` | `[{ value, enabled? }]` | replaces the set, at most 10, same URI rules |
| `web_origins` | `[string]` | replaces the set, at most 10, origin rules of the create operation |

`kind` and `client_id` never change. `applications.create` is unchanged (its
`redirect_uris` stays a list of strings).

Answer: `{ id }`, as today.

### `applications.reveal_secret`

`{ "type": "applications.reveal_secret", "id": "<uuid>" }`. Answer (sealed):
`{ "client_secret": "<string>" }`. It reads `GET /clients/{id}/client-secret`. A public client
has no secret: the request is `Rejected` ("this application has no secret"). Access class:
write (MANAGE_INSTANCES), because it exposes a secret. The result is sealed like every other
and is never audited or logged; `Debug` redacts it. The operation itself is recorded like
every other.

Database: a migration adds `applications.reveal_secret` to `iam_requests_operation_check`.
`IamOperationKind::as_str` is exactly the `type` string.

## Operator to FerrisKey

All under `/realms/{realm}/clients`; realm and ids go through `segment()`.

- get: `GET /clients/{id}`, then `GET /redirects`, `GET /post-logout-redirects` and
  `GET /web-origins`. Shapes are those of FerrisKey's OpenAPI (`RedirectUri`
  `{id, client_id, value, enabled}`, `WebOrigin` `{id, client_id, value}`).
- update, client fields: `GET /clients/{id}` first, then one `PATCH /clients/{id}` with the present fields. The `GET` exists because FerrisKey's PATCH clears every token lifetime that the body leaves out, so the PATCH always carries the four lifetimes: the new value, `null`, or the value just read.
  (`UpdateClientValidator`: `name`, `enabled`, `consent_required`, `require_pkce`,
  `direct_access_grants_enabled`, `oauth_device_code_grant_enabled`,
  `access_token_lifetime`, `refresh_token_lifetime`, `id_token_lifetime`,
  `temporary_token_lifetime`, `backchannel_logout_uri`,
  `backchannel_logout_session_required`). `null` clears where FerrisKey accepts it.
- update, lists: read the current set, then for each list: `POST` the values that are
  missing (`{ value, enabled }`), `DELETE` the ones that are gone, and `PUT .../{uri_id}`
  `{ enabled }` for those whose `enabled` differs. Redirect lists use `/redirects` and
  `/post-logout-redirects`; web origins use `/web-origins` (post and delete only).
  Order: POST first, then PUT, then DELETE, so the set is never empty in between. The
  existing kind rules against the real client still hold for `redirect_uris`.
- reveal_secret: `GET /clients/{id}` to refuse a public client, then
  `GET /clients/{id}/client-secret`.
- A FerrisKey 404 is `IamError::rejected("the realm or the application was not found")`;
  5xx, 408, 429 and connection failures are `Retry`.

## Out of scope

Rotating the secret (FerrisKey has no endpoint), maintenance mode and its whitelist, token
exchange policies, SAML, scopes and roles of the client, `client_id` changes.

## Acceptance

1. `applications.update` accepts each new field and refuses: an empty update, a lifetime of 0
   or above 2592000, a `backchannel_logout_uri` that is not an absolute https (or loopback
   http) URI, more than 10 entries in a list, an unknown field.
2. `applications.reveal_secret` is accepted with a uuid `id`, refused without one, and is a
   write.
3. Each body round-trips API to payload to Genesis to the operator.
4. `applications.get` answers the shape above, with `id` and `enabled` on redirect entries.
5. `update` toggles a redirect URI with a single `PUT` and no `POST` or `DELETE`.
6. `update` with `web_origins` posts the missing ones and deletes the extra ones only.
7. `update` with only lifetimes makes one `GET` of the client, one `PATCH` and no list call.
8. `reveal_secret` of a public client is `Rejected`; of a confidential one it answers the secret.
9. No result `Debug` or log line contains a client secret.
10. The console page reads the detail, edits the settings and lists, saves them in one go, and
    reveals the secret on demand.
