# Feature flags

A feature flag switches a capability on or off without a release. Operators change flags from the console, globally or for one organisation.

## What a flag is

- A variant of the `Feature` enum in `libs/autharie-domain/src/features/mod.rs`. The set of flags is defined in code. The console cannot create or delete one.
- Each flag has a stable string key (`Feature::as_str`), a human description, and an entry in `Feature::ALL`.
- The database stores only answers:
  - `feature_flags(key, enabled_by_default, updated_at, updated_by)`: the installation-wide default. A missing row means `false`.
  - `organisation_feature_flags(organisation_id, key, enabled, updated_at, updated_by)`: an override for one organisation. Deleted with the organisation.
- A key found in the database that no variant defines (a flag removed in a later release) is ignored when reading.

## Resolution order

For an organisation and a flag, the first that applies wins:

1. the organisation override, if one exists (`true` or `false`);
2. the installation default, if a row exists;
3. `false`.

This is `features::resolve`, a pure function with unit tests.

## Adding a flag

1. Add a variant to `Feature` in `libs/autharie-domain/src/features/mod.rs`.
2. Give it a key in `as_str` and a sentence in `description`, and add it to `Feature::ALL` (and update the array length).
3. Gate the behaviour in the application or domain layer, not in an HTTP handler: call `features::service::require_enabled(&repository, organisation_id, Feature::YourFeature)`. It returns `CoreError::FeatureNotEnabled`, which the API maps to `403` with code `E_FEATURE_NOT_ENABLED` and a message naming the feature.
4. Refresh `openapi.json` with `make openapi`, then add the variant and gate the screen in the console (github.com/autharie/console).
5. No migration is needed. Existing databases treat the new flag as off until someone sets it.
6. Tests that exercise the gated behaviour must enable the flag for their organisation in their setup, for example by inserting a row in `organisation_feature_flags`.

## Endpoints

Operator endpoints sit under `/platform` and are checked against platform rights, read from the database on every request.

| Method and path | Right | Purpose |
| --- | --- | --- |
| `GET /platform/features` | `view_estate` | Every flag with its key, description, `enabled_by_default`, and the number of organisation overrides on and off. |
| `PUT /platform/features/{key}` | `operate_fleet` | Body `{ "enabled_by_default": bool }`. Unknown key: `404`. Recorded in the fleet audit trail as `feature.default_changed` when the value changes. |
| `GET /platform/organisations/{organisation_id}/features` | `view_estate` | Every flag with `key`, `description`, `default`, `override` (`true`, `false` or `null`) and `effective`. Unknown organisation: `404`. |
| `PUT /platform/organisations/{organisation_id}/features/{key}` | `act_on_tenant` | Body `{ "enabled": bool \| null }`. `null` clears the override. The field is required. Unknown organisation or key: `404`. Recorded in the organisation audit trail as `organisation.feature.changed` when the value changes. |

Member endpoint:

| Method and path | Access | Purpose |
| --- | --- | --- |
| `GET /organisations/{organisation_id}/feature-flags` | Members who can view the organisation's deployments | `{ "enabled": ["customer_cloud"] }`: the effective keys only. |

The member endpoint is `feature-flags` rather than `features` because `GET /organisations/{organisation_id}/deployments/{deployment_id}/features` already lists the features a deployment's subscription opens.

## `customer_cloud`

- Key: `customer_cloud`.
- Description: deploy into the customer's own cloud account (bring your own cloud).
- Gate: `AutharieService::create_deployment` refuses a deployment whose distribution is `customer_cloud` with `403 E_FEATURE_NOT_ENABLED` unless the flag is enabled for the organisation. The caller must first hold the right to create deployments, so the flag state is not disclosed to non-members.
- Off by default. Enable it for one organisation with an override, or for everyone by switching the default on.

## `agents`

- Key: `agents`.
- Description: connect MCP servers and agents to a deployment (MCP gateway, policies, agent registry).
- Gate: the agent services in `libs/autharie-core/src/application/agents/` refuse these writes with `403 E_FEATURE_NOT_ENABLED` unless the flag is enabled for the organisation: registering an MCP server, creating or updating a policy, enabling agents, approving an agent, setting the approval mode, creating an autonomous agent. Reads, disabling agents, block, unblock, delete, secret rotation and data plane reports stay open, and existing objects are untouched.
- The customer's own switch `organisations.mcp_enabled` (organisation settings) is separate and still applies behind this flag.
- Off by default. The console hides the Agents tab and the organisation's MCP setting while it is off.
- Tests that exercise agents enable it in their setup, for example by inserting `organisation_feature_flags (key = 'agents', enabled = true)`.

## `offer_launch`

- Key: `offer_launch`.
- Description: choose the Launch offer for a deployment.
- Gate: `offers::require_open`, called by `AutharieService::create_deployment` and `change_subscription` with the offer of the chosen tier, before anything is written. A tier whose offer is Launch is refused with `403 E_FEATURE_NOT_ENABLED` unless the flag is enabled for the organisation. `GET /organisations/{organisation_id}/billing/tiers` omits those tiers for an organisation without the flag, and `GET /offers` omits them unless the installation default is on. Existing deployments and the restore of a backup are never gated: turning the flag off changes nothing for them.
- Off by default. Enable it for one organisation with an override, or for everyone by switching the default on.
- Tests that create a deployment on a Launch tier enable it in their setup, for example by inserting `organisation_feature_flags (key = 'offer_launch', enabled = true)`.

## `offer_starter`

- Key: `offer_starter`.
- Description: choose the Starter offer for a deployment.
- Gate: the same as `offer_launch`, for a tier whose offer is Starter.
- Off by default. Enable it for one organisation with an override, or for everyone by switching the default on.
- Tests that create a deployment on a Starter tier enable it in their setup, for example by inserting `organisation_feature_flags (key = 'offer_starter', enabled = true)`.

## `offer_dev`

- Key: `offer_dev`.
- Description: create deployments on the Dev offer (a one-node cluster of the deployment's own, no load balancer).
- Gate: the same as `offer_launch`, for a tier whose offer is Dev.
- Off by default. Enable it for one organisation with an override, or for everyone by switching the default on.
- Tests that create a deployment on a Dev tier enable it in their setup, for example by inserting `organisation_feature_flags (key = 'offer_dev', enabled = true)`.
