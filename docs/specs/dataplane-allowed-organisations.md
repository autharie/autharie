# Data plane allowed organisations

Spec id: `access`. Acceptance tags are `@spec-access-<n>`.

## Goal

An operator limits a shared data plane to a list of organisations. Only those organisations get new deployments placed on it. A plane with no list stays open to every organisation the offer lets in.

## Context

- A deployment offer names its data planes (`PlacementRequest::candidates`). Placement picks the first shared plane with room among them (`DataPlaneRepository::find_available`).
- Access to the Launch and Starter offers is a feature flag per organisation (`offer_launch`, `offer_starter`). The flag opens every plane of the offer at once. There is no way to give plane P to organisations A and B and plane Q to organisation C.
- `DataPlaneAllocation::Dedicated`, `Exclusive` and `Customer` already belong to one organisation. Only `Shared` planes are open to several.

Decisions taken on 2026-12-12:

- The list is per data plane and is edited in the backoffice. An empty list means open.
- Removing an organisation from the list keeps its existing deployments on the plane. Only new placements are refused. The backoffice shows those organisations.
- This ships in its own pull request, on top of the platform cluster shape work.

## Glossary

| Term | Definition | Rejected synonym |
| --- | --- | --- |
| allowed organisations | The organisations a shared data plane accepts new deployments from. Empty means every organisation. | allowlist, ACL, tenants |
| open plane | A shared data plane with no allowed organisations. | public plane |
| restricted plane | A shared data plane with at least one allowed organisation. | private plane (a dedicated plane is the private one) |
| hosted outside the list | An organisation with live deployments on a restricted plane that is not in its allowed organisations. | |

## Invariants

- Only a shared data plane has allowed organisations. [domain: service refuses, test]
- A plane has at most 100 allowed organisations, each listed once. [constructor: `AllowedOrganisations::new`]
- Every allowed organisation exists. [FK `ON DELETE CASCADE`, and a check before the write]
- Placement never puts a new deployment of organisation C on a restricted plane whose list does not hold C. [SQL in `find_available`, Postgres test]
- Removing a plane or an organisation removes its rows. [FK `ON DELETE CASCADE`, Postgres test]

## Out of scope

- Moving the deployments of an organisation that was removed from the list.
- `region_blocked_by_deployment_count` ignores the list. It is asked only after the access check below, so the only wrong answer is "deployment limit" where "no room" would be exact.
- A count of allowed organisations in the data plane list (`GET /platform/dataplanes`).
- Restricting dedicated, exclusive or customer planes.

## Changes

Persistence (migration `dataplane_allowed_organisations`):

```sql
CREATE TABLE data_plane_organisations (
    data_plane_id   UUID NOT NULL REFERENCES data_planes(id) ON DELETE CASCADE,
    organisation_id UUID NOT NULL REFERENCES organisations(id) ON DELETE CASCADE,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (data_plane_id, organisation_id)
);
CREATE INDEX data_plane_organisations_organisation ON data_plane_organisations (organisation_id);
```

Domain (`autharie-domain/src/dataplane/access.rs`):

- `AllowedOrganisations` holds a sorted, deduplicated set of `OrganisationId`, at most 100. `new(ids)` refuses with `AccessError::TooMany { max: 100, given }`. `is_open()` is true when empty.
- Port `DataPlaneAccessRepository`, separate from `DataPlaneRepository` so the existing fakes do not change:
  - `allowed(&DataPlaneId) -> Vec<OrganisationId>`
  - `replace(&DataPlaneId, &AllowedOrganisations)`: deletes the rows of the plane, then inserts the new ones.
  - `hosted_outside(&DataPlaneId) -> Vec<(OrganisationId, u32)>`: organisations with deployments not deleted on the plane that are not in its list, with their deployment count. Empty when the plane is open.
  - `admits_any(&OrganisationId, candidates: &[DataPlaneId], region: Option<&Region>) -> bool`: whether at least one shared plane of the scope is open or lists the organisation. The scope is the candidates when not empty, otherwise the shared planes of the region, as in `find_available`. Status, liveness and room are ignored.
- `DataPlaneAccessService`:
  - `get_access(identity, dataplane_id) -> DataPlaneAccess` requires the right that `GET /platform/dataplanes/{id}` requires.
  - `set_allowed_organisations(identity, dataplane_id, ids) -> DataPlaneAccess` requires `PlatformRight::OperateFleet`. The checks run in this order: the plane exists, else `NotFound`; the plane is `Shared`, else `AccessError::NotShared`; `AllowedOrganisations::new`; every organisation exists, else `NotFound` naming the first unknown id. When the new set equals the stored one, nothing is written. Otherwise the rows are replaced and one audit entry `dataplane.organisations_changed` is written, with `added` and `removed` ids in its metadata.
  - `DataPlaneAccess { allowed: Vec<OrganisationSummary>, hosted_outside: Vec<HostedOrganisation> }`, where `OrganisationSummary { id, name, slug }` and `HostedOrganisation { id, name, slug, deployments: u32 }`. Both are sorted by name.
- `DeploymentServiceImpl::place_on_shared`, when `find_available` returns nothing:
  - with candidates: if `admits_any` is false, `CoreError::NoDataPlaneOpenToOrganisation`; otherwise the current `NoDataPlaneAvailable`.
  - without candidates: `region_is_served` first, then `admits_any`, then the deployment-count check, then `NoDataPlaneAvailable`.
- The platform build (`POST /platform/dataplanes`) takes an optional `organisation_ids`. It is accepted with `blueprint: launch` only, and refused with `starter` (`AccessError::NotShared`). The list is validated as above and stored in the same transaction as the plane, so no deployment can land on the plane before its list exists.

Postgres (`autharie-postgres`):

- `find_available`, both statements, gains:

  ```sql
  AND (dp.mode <> 'shared'
       OR NOT EXISTS (SELECT 1 FROM data_plane_organisations a WHERE a.data_plane_id = dp.id)
       OR EXISTS (SELECT 1 FROM data_plane_organisations a
                  WHERE a.data_plane_id = dp.id AND a.organisation_id = <organisation param>))
  ```

- `.sqlx/` is regenerated.

API:

- `GET /platform/dataplanes/{dataplane_id}/organisations` answers `200 DataPlaneAccessResponse`.
- `PUT /platform/dataplanes/{dataplane_id}/organisations` takes `{ "organisation_ids": [uuid] }`, replaces the list and answers `200 DataPlaneAccessResponse`.
- `DataPlaneAccessResponse { allowed: [{ id, name, slug }], hosted_outside: [{ id, name, slug, deployments }] }`.
- `BuildDataPlaneRequest` gains `organisation_ids: Option<Vec<Uuid>>`.
- Errors:
  - `AccessError::TooMany` gives `400 E_INVALID_ACCESS`.
  - `AccessError::NotShared` gives `409 E_ACCESS_NOT_SHARED`.
  - An unknown plane or organisation gives `404 E_NOT_FOUND`.
  - `CoreError::NoDataPlaneOpenToOrganisation` gives `409 E_NO_DATAPLANE_FOR_ORGANISATION`, with the message "no data plane of this offer accepts deployments from this organisation".
- `openapi.json` is regenerated.

Console:

- The data plane page shows an "Organisations" section on a shared plane. An open plane reads "Open to every organisation that has the offer." A restricted plane lists the allowed organisations by name.
- An "Edit organisations…" button opens the sheet `?sheet=organisations:<id>`. The sheet reuses the search and checkbox picker of announcements, moved to a shared component. Saving sends the `PUT`. When `hosted_outside` is not empty, a callout names each organisation and its deployment count and says those deployments stay on the plane.
- The build sheet, for `blueprint: launch`, shows the same picker, optional, with the hint "Leave empty to open the plane to every organisation that has the offer."

## Acceptance

- `@spec-access-1` Scenario: an open plane P and organisation C. Then C's deployment is placed on P.
- `@spec-access-2` Scenario: plane P restricted to A and B, and an open plane Q, both in the offer with room. Then A's deployment can be placed on P, and C's deployment is placed on Q, never on P.
- `@spec-access-3` Scenario: the only plane of the offer is restricted to A and B, and C asks for a deployment. Then the answer is `409 E_NO_DATAPLANE_FOR_ORGANISATION`, and no deployment or subscription row exists.
- `@spec-access-4` Scenario: the only plane of the offer is restricted to A, and full. Then A's deployment is refused with `NoDataPlaneAvailable`, not with `E_NO_DATAPLANE_FOR_ORGANISATION`.
- `@spec-access-5` Scenario: a `PUT` on a dedicated, exclusive or customer plane. Then the answer is `409 E_ACCESS_NOT_SHARED`, and nothing is written.
- `@spec-access-6` Scenario: a `PUT` naming an organisation that does not exist. Then the answer is `404 E_NOT_FOUND`, and the stored list is unchanged.
- `@spec-access-7` Scenario: a `PUT` with 101 ids. Then the answer is `400 E_INVALID_ACCESS`. A `PUT` naming A twice stores A once.
- `@spec-access-8` Scenario: P is restricted to A and C, C has 2 deployments on P, and a `PUT` sets the list to A. Then the answer is `200`, C's deployments still run on P, `hosted_outside` holds C with 2, and C's next deployment is not placed on P.
- `@spec-access-9` Scenario: a `PUT` with the stored list. Then no audit entry is written. A `PUT` that adds B and removes C writes one `dataplane.organisations_changed` entry with `added: [B]` and `removed: [C]`.
- `@spec-access-10` Scenario: a `PUT` with an empty list on a restricted plane. Then the plane is open again.
- `@spec-access-11` Scenario: a caller without `operate_fleet` sends a `PUT`. Then the answer is `403`, and nothing is written.
- `@spec-access-12` Scenario: a Launch build with `organisation_ids: [A]`. Then the plane exists with the list [A]. A Starter build with `organisation_ids` is refused with `409 E_ACCESS_NOT_SHARED`, and no plane exists.
- `@spec-access-13` Scenario: a restricted plane is removed, or an allowed organisation is deleted. Then its rows in `data_plane_organisations` are gone.
- `@spec-access-14` Scenario: in the console, an operator opens a restricted plane, edits the list, and removes an organisation that hosts deployments. Then the sheet shows the callout before saving, and the page shows the new list after saving.
- `@spec-access-15` Scenario: P is restricted to A, Q is restricted to A and B, and A is soft-deleted. Then A has no row left in `data_plane_organisations`, P is open again and takes C's deployment, and Q stays restricted to B. A trigger on `organisations.deleted_at` removes the rows in the same transaction, whatever code path deletes the organisation.
