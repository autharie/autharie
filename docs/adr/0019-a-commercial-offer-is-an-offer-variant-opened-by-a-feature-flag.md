# 0019. A commercial offer is an `Offer` variant opened by a feature flag

Status: accepted
Date: 2026-12-11

## Context
The offer document of 2026-12-11 lists Freemium, Launch, Starter, Business and Enterprise. Each fixes infrastructure: shared or dedicated, node type and count, database replicas and storage. Operators must be able to open an offer to chosen organisations before everyone gets it.

Three things exist. `Offer` is a closed enum for size and placement (`Free`, `Sandbox`, `Standard`, `Scale`, `Private`). `Tier` is a catalogue row with a price that points at an offer. `Plan` is an organisation level set by staff, which opens offers only on the path without a tier. No rule limits which organisation may pick which tier. Feature flags have a default and an override per organisation.

## Decision
Each commercial offer is a variant of `Offer`, and its infrastructure is decided in code. An offer added from now on is opened by one `Feature` flag of its own, off by default, and can only be chosen through a catalogue tier. `Sandbox`, `Standard`, `Scale` and `Private` are retired: no new tier may point at them, and deployments on them keep running. The tier keeps the price, the visibility and the data planes.

## Alternatives rejected
- Infrastructure fields on the `Tier` row and an access table per tier code: an operator could save a cluster shape the platform cannot build, and a flag cannot name a row created at run time.
- Gating by `Plan`: it needs a fifth plan for Launch, it is per organisation while an offer is per deployment, and it has no default that can be switched for everyone.
- Extending the organisation offer overrides to tiers: a second per-organisation switch beside the flags, with no installation-wide default.

## Consequences
- Gains: opening an offer to one organisation or to everyone uses the flag screens that exist. An offer the platform cannot place cannot be a variant.
- Costs: a new offer is a release, and a flag is added to `Feature` for each one.
- What becomes harder: `Plan` and `Offer` both have a `Starter`. `Plan` still sets member and deployment quotas and rollout targeting, so it has to be retired or derived in a later decision.
