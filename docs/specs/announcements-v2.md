# Announcements v2: rich content, audience, scheduling, images

Goal

Staff writes an announcement as a header image, a list of points and a button, sends it to everyone or to chosen organisations, schedules it, and sees how many users read it.

Context

v1 (`docs/specs/announcements.md` in `autharie/console`) ships a title, a plain body and an https link, shown to every signed-in user. The control plane half is merged (`autharie/autharie#16`); the console half is `autharie/console#64` and merges before any v2 work.

Decided with the product owner (2026-12-07):

- In: header image, points, category, important announcement, end date, button to a console page, unpublish, view and click counters, scheduled publishing, audience by organisation.
- Points replace the free body.
- Audience by offer and by role waits for the offers work to finish.
- Images are stored in the RustFS already deployed with the control plane.

This spec supersedes v1 invariants I2, I3 and I4 and its "Out of scope" lines on targeting by organisation, images, categories, scheduled publishing and per-announcement read state.

Glossary

| Term      | Definition                                                                                        | Rejected synonym                                        |
| --------- | ------------------------------------------------------------------------------------------------- | ------------------------------------------------------- |
| Point     | One line of an announcement: an icon, a title, a text.                                            | "feature", "bullet"                                     |
| Category  | What kind of change an announcement is: `new`, `improvement`, `fix`, `maintenance`.               | "tag", "type"                                           |
| Audience  | Who an announcement is for: everyone, or the members of listed organisations.                     | "target", "segment"                                     |
| State     | Where an announcement is in time: `draft`, `scheduled`, `live`, `expired`. Derived, never stored. | "status" (the v1 stored column)                         |
| Read      | The fact that one user was shown one announcement.                                                | "seen" as a noun, "view" (a view is the count of reads) |
| Action    | The button of an announcement: a label and a target.                                              | "link" (v1), "CTA"                                      |
| Important | An announcement shown in a dialog at the next load, once per user.                                | "pinned", "urgent"                                      |

Invariants

- J1. A user only ever receives announcements that are `live` and whose audience includes them. Drafts, scheduled and expired announcements never leave the platform routes. [test, SQL against a real Postgres]
- J2. State is a function of `published_at`, `expires_at` and the current time. Nothing stores it and no background job moves it. [type: `AnnouncementState::at(published_at, expires_at, now)`]
- J3. An audience of organisations that lost all its organisations reaches nobody. It never widens to everyone. [type: `Audience` enum stored with its kind; test on organisation deletion]
- J4. An announcement holds 1 to 6 points. Bounds: point title 1..60, point text 1..240, action label 1..30, all after trim. [type: `Points`, `PointTitle`, `PointText`, `ActionLabel` newtypes]
- J5. `icon` and `category` are closed enums on both sides. An unknown value is refused, never defaulted. [type]
- J6. Every text field is rendered as text. The console never injects it as HTML. [test]
- J7. An image is PNG, JPEG or WebP, decided from its first bytes and not from the `Content-Type` header, and weighs at most 2 MB. SVG is refused. [type: `ImageFormat::sniff`, `ImageBytes` constructor]
- J8. A read is recorded once per user and announcement. Editing, unpublishing or republishing an announcement keeps its reads: it does not become unread again for a user who saw it. [type: primary key `(announcement_id, user_id)`; test]
- J9. `expires_at` is later than `published_at` and, when written, later than now. [type: constructor returning `Result`]
- J10. Each platform write is recorded in the fleet trail with the acting subject. Point texts are not copied into the trail. [test]
- J11. An action target is an https URL or a console page slug. The control plane validates the slug's shape and does not know the console's routes. [type: `ActionTarget` enum]

Out of scope

- Audience by offer or by role.
- Email or any notification outside the console.
- Markdown or rich text in a point. More than one image per announcement. Image cropping or resizing on the server.
- Translations: announcements stay written in English.
- A public changelog page.
- Naming who read an announcement: the platform only sees counts.
- Showing FerrisKey release notes to customers.

Design

Domain (`autharie-domain::announcements`)

- `Announcement { id, title, category, important, image: Option<ImageKey>, points: Points, action: Option<Action>, audience: AnnouncementAudience, published_at: Option<DateTime>, expires_at: Option<DateTime>, created_at, updated_at }`.
- `Point { icon: AnnouncementIcon, title: PointTitle, text: PointText }`.
- `Action { label: ActionLabel, target: ActionTarget }`, `ActionTarget = Url(AnnouncementLink) | Page(ConsolePage)`. `ConsolePage` accepts `^[a-z]+(\.[a-z-]+){1,3}$`, at most 60 characters.
- `Audience = Everyone | Organisations(NonEmpty<OrganisationId>)` on write (1..200 ids); on read the list may be empty (J3).
- `AnnouncementState = Draft | Scheduled | Live | Expired`, computed by `AnnouncementState::at`.
- `ImageKey`: 128 random bits, hex. A new key on every upload.
- Use cases added: schedule or publish, unpublish, set image, remove image, record a read, record a click, read stats. Every query that depends on time takes `now` as a parameter; no `now()` in SQL.

Ports

- `AnnouncementRepository` (existing, owner `autharie-domain`) grows the methods above. Static dispatch, `impl Future` in the trait, as today.
- `AnnouncementImageStore` (new, owner `autharie-domain`): `put(&ImageKey, ImageFormat, ImageBytes)`, `get(&ImageKey) -> Option<(ImageFormat, Bytes)>`, `delete(&ImageKey)`. Static dispatch: one adapter in production, one in-memory in tests.

Adapters

- Postgres: `announcements` loses `body`, `link`, `status`; gains `category`, `important`, `image_key`, `points JSONB`, `action JSONB`, `audience TEXT`, `expires_at`. New tables `announcement_organisations (announcement_id, organisation_id)` and `announcement_reads (announcement_id, user_id, seen_at, clicked_at NULL)`, both cascading on delete. `users.announcements_seen_at` is dropped after a backfill: one read per user and announcement published before that date.
- Migration of v1 rows: `body` becomes one point (`sparkles`, title = the announcement title cut at 60, text = body cut at 240); `link` becomes an action labelled "Learn more"; category `new`; audience `everyone`.
- S3 (`autharie-s3`): `AnnouncementImageStore` over a bucket of its own, `ANNOUNCEMENT_IMAGE_BUCKET`, created at startup like the archive bucket. Not the archive bucket: its lifecycle and encryption rules are written for backups. When the variable is empty, image routes answer `503` and everything else works.

Image delivery (ADR to write in the control plane PR)

The control plane serves the bytes at `GET /announcement-images/{key}`, without authentication, with `Cache-Control: public, max-age=31536000, immutable`. The key is unguessable and changes on every upload. Rejected: a public bucket (the same RustFS holds backups; one policy mistake exposes archives), and presigned URLs (they need a public S3 endpoint in the control plane's configuration and they expire inside cached answers). An `<img>` cannot send the bearer token, which rules out an authenticated route.

Errors

`AnnouncementError` gains `NotPublished`, `ImageTooLarge`, `UnsupportedImage`, `ImagesUnavailable`. HTTP: `400` field outside its bounds (names the field), `403 MissingPlatformRight`, `404` unknown id or an announcement the caller cannot see, `409` publishing a `live` or `expired` announcement or unpublishing a draft, `413`, `415`, `503`.

Console

- One `AnnouncementCard` component renders an announcement: image, or a gradient with the category icon; category badge; title; date; points; button. The panel, the important dialog and the editor preview all use it, so the preview cannot drift from what users see.
- "What's new" panel: cards, newest first. Opening it calls `PUT /announcements/seen`.
- Important dialog: at app load, when `unread.important` is set, the card opens in a dialog. Closing it or pressing its button calls `PUT /announcements/{id}/seen`. An important announcement published mid-session shows at the next load; the dot shows meanwhile.
- Button: a `url` target opens in a new tab. A `page` target is resolved by a console registry (`organisation.deployments`, `deployment.backups`, `identity.agents`, ...) with the organisation, deployment and realm of the current URL; when the page needs a deployment or a realm the user is not in, it goes to the organisation's deployments list. An unknown slug hides the button. Pressing the button calls `PUT /announcements/{id}/click`.
- Editor: a page, not a sheet, at `/platform/announcements/new` and `/platform/announcements/$announcementId`, form on the left and live preview on the right. Sections: Title, Category, Header image, Points (add, reorder, remove), Button (external link or console page), Audience (Everyone, or organisations picked from `GET /platform/organisations`), Options (Important, End date), Publication (Draft, Publish now, Schedule).
- Save runs up to three calls in order: create or patch, image, publication. A failure names the step in a toast; what was saved before stays saved as a draft.
- Platform list: title, category, state badge, audience ("Everyone" or "3 organisations"), published date, views, clicks. Row actions: Edit, Publish or Unpublish, Delete, each destructive one with confirmation.

Acceptance (Gherkin)

Control plane

```
@spec-ann2-1  Scenario: Given an announcement for organisation A, when a member of A and a member of B list announcements, then only the member of A receives it and only their unread count rises.
@spec-ann2-2  Scenario: Given an announcement scheduled for T, when a user lists at T-1s and at T, then it is absent, then present and unread.
@spec-ann2-3  Scenario: Given a live announcement expiring at T, when a user lists at T, then it is absent and no longer counted as unread.
@spec-ann2-4  Scenario: Given an announcement whose only organisation is deleted, when any user lists, then nobody receives it.
@spec-ann2-5  Scenario: Given a user who read a live announcement, when staff unpublishes, edits and republishes it, then that user's unread count stays at zero and the view count is unchanged.
@spec-ann2-6  Scenario: Given an unread important live announcement, when the user reads the unread count, then `important` carries it; after `PUT /announcements/{id}/seen` it is null.
@spec-ann2-7  Scenario: Given two users who saw an announcement and one who pressed its button twice, when staff lists, then `views` is 2 and `clicks` is 1.
@spec-ann2-8  Scenario: When staff sends 0 or 7 points, a point title of 61 characters, an unknown icon or an unknown category, then the answer is 400 naming the field and nothing is stored.
@spec-ann2-9  Scenario: When staff uploads a 3 MB PNG, an SVG, or a text file sent as image/png, then the answers are 413, 415 and 415.
@spec-ann2-10 Scenario: Given an uploaded image, when anyone fetches `image_path` without a token, then the bytes come back with the sniffed content type; after a second upload the first path answers 404.
@spec-ann2-11 Scenario: When staff schedules in the past, sets an end date before the publication date, publishes a live announcement or unpublishes a draft, then the answers are 400, 400, 409 and 409.
@spec-ann2-12 Scenario: When a user calls seen or click on an announcement outside their audience, then the answer is 404 and no read is stored.
@spec-ann2-13 Scenario: Given v1 rows, when the migration runs, then each has one point, category `new`, audience `everyone`, and every user's unread count is what it was.
@spec-ann2-14 Scenario: Each platform write (create, edit, schedule, publish, unpublish, image set, image removed, delete) adds one trail entry without point texts.
@spec-ann2-15 Scenario: Create, edit, publish, unpublish, image and delete answer 403 without the operator role.
```

Console

```
@spec-ann2-20 Scenario: The card renders image or gradient, category badge, points and button; a point text containing `<b>` shows as literal text.
@spec-ann2-21 Scenario: With `unread.important` set at load, the dialog opens once; closing it calls seen and it does not reopen on reload.
@spec-ann2-22 Scenario: A `page` action resolves with the current organisation; a deployment page outside a deployment goes to the deployments list; an unknown slug renders no button.
@spec-ann2-23 Scenario: The editor preview shows the form's current values through the same card component.
@spec-ann2-24 Scenario: An invalid form (no point, long title, schedule without a date, organisations audience with none picked) shows the field error and sends nothing.
@spec-ann2-25 Scenario: When the image call fails after the draft is saved, the toast names the image step and the list shows the draft.
@spec-ann2-26 Scenario: The Platform list shows state, audience, views and clicks; Unpublish asks for confirmation and refreshes the list.
```

Simulation

No. Writes touch one row or one `(announcement, user)` pair and the primary key settles concurrent reads. Time is an input (`now`), so J1 and J2 are covered by plain tests at chosen instants.

Workstreams

| Name      | Mission                                                                                                   | Depends on           | Owned files                                                                                                                                                                    |
| --------- | --------------------------------------------------------------------------------------------------------- | -------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| cp-model  | Migration, domain v2, repository, routes except images, `make openapi`. One PR in `autharie/autharie`.    | #64 merged           | `libs/autharie-domain/src/announcements/`, `libs/autharie-postgres/src/announcements/`, `libs/autharie-api/src/handlers/{announcements,platform/announcements.rs}`, migrations |
| cp-images | Image store port, S3 adapter, bucket at startup, three image routes, chart values, ADR. One PR.           | cp-model             | `libs/autharie-s3/`, `libs/autharie-api/src/objectstore.rs`, `charts/autharie-control-plane/`, `docs/adr/`                                                                     |
| ui-reader | Regenerated client, `AnnouncementCard`, panel, important dialog, page registry, click. One PR in console. | cp-model             | `src/api/`, `src/domain/announcements/`                                                                                                                                        |
| ui-editor | Editor page with preview, image upload, audience picker, list columns and actions. One PR in console.     | ui-reader, cp-images | `src/domain/platform/pages/**/announcement*`, `src/routes/platform.tsx`                                                                                                        |

Frozen contracts

```
AnnouncementIcon = "plug" | "sparkles" | "rocket" | "chart" | "bell" | "calendar" | "document" | "users"
                 | "shield" | "bolt" | "image" | "message" | "settings" | "map" | "wrench" | "star"
AnnouncementCategory = "new" | "improvement" | "fix" | "maintenance"
AnnouncementState    = "draft" | "scheduled" | "live" | "expired"

AnnouncementPoint    = { icon: AnnouncementIcon, title: string, text: string }
AnnouncementAction   = { label: string, target: { kind: "url", url: string } | { kind: "page", page: string } }
AnnouncementAudience = { kind: "everyone" } | { kind: "organisations", organisation_ids: uuid[] }

Announcement = {
  id: uuid,
  title: string,                  // 1..120
  category: AnnouncementCategory,
  important: boolean,
  image_path?: string | null,     // "/announcement-images/<key>", relative to the API root; added by cp-images
  points: AnnouncementPoint[],                // 1..6
  action?: AnnouncementAction | null,
  published_at?: string | null,   // RFC 3339
  created_at: string,
  updated_at: string,
  body: string,                   // deprecated, see Compatibility
  link?: string | null,           // deprecated, see Compatibility
}

PlatformAnnouncement = Announcement & {
  state: AnnouncementState,
  audience: Audience,
  expires_at?: string | null,
  stats: { views: number, clicks: number },
}
```

| Method and path                                   | Who                | Body                                                                      | Answer                                                                                      |
| ------------------------------------------------- | ------------------ | ------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------- |
| `GET /announcements?cursor&limit`                 | any signed-in user |                                                                           | `{ data: [Announcement], next_cursor? }`, live and in audience, newest `published_at` first |
| `GET /announcements/unread`                       | any signed-in user |                                                                           | `{ data: { count, important?: Announcement \| null } }`                                     |
| `PUT /announcements/seen`                         | any signed-in user |                                                                           | `204`, a read for every announcement the caller can see                                     |
| `PUT /announcements/{id}/seen`                    | any signed-in user |                                                                           | `204`                                                                                       |
| `PUT /announcements/{id}/click`                   | any signed-in user |                                                                           | `204`, also records the read                                                                |
| `GET /announcement-images/{key}`                  | anyone             |                                                                           | the image bytes                                                                             |
| `GET /platform/announcements?cursor&limit`        | `view_estate`      |                                                                           | `{ data: [PlatformAnnouncement], next_cursor? }`, newest `created_at` first                 |
| `POST /platform/announcements`                    | `operate_fleet`    | `{ title, category, important?, points, action?, audience, expires_at? }` | `201 { data: PlatformAnnouncement }`, state `draft`                                         |
| `PATCH /platform/announcements/{id}`              | `operate_fleet`    | any of the fields above; `action: null` and `expires_at: null` clear them | `{ data: PlatformAnnouncement }`                                                            |
| `PUT /platform/announcements/{id}/publication`    | `operate_fleet`    | `{ at?: string \| null }`: absent publishes now, a future date schedules  | `{ data: PlatformAnnouncement }`                                                            |
| `DELETE /platform/announcements/{id}/publication` | `operate_fleet`    |                                                                           | `{ data: PlatformAnnouncement }`, state `draft`                                             |
| `PUT /platform/announcements/{id}/image`          | `operate_fleet`    | the raw image bytes                                                       | `{ data: PlatformAnnouncement }`                                                            |
| `DELETE /platform/announcements/{id}/image`       | `operate_fleet`    |                                                                           | `{ data: PlatformAnnouncement }`                                                            |
| `DELETE /platform/announcements/{id}`             | `operate_fleet`    |                                                                           | `204`                                                                                       |

`PUT /platform/announcements/{id}/status` (v1) is removed.

Compatibility

The control plane deploys before the console. Until console v2 is in production, the v1 "What's new" panel keeps working because `Announcement` still carries `body` (each point as "title" then "text", joined by blank lines) and `link` (the action's URL when its target is a URL). Both are removed in a follow-up PR once console v2 is live. The v1 Platform form stops working between the two deployments; only staff sees it.

Risks / open questions

| Risk                                                                                                                                                                                           | Owner     |
| ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------- |
| The migration cuts a v1 body at 240 characters. Run `SELECT count(*) FROM announcements` on production before deploying; expected 0 or close.                                                  | Nathael   |
| The console client on `main` is generated from the unmerged control plane branch `feat/offer-pricing`. `ui-reader` must regenerate from a revision that holds both that branch and `cp-model`. | Nathael   |
| Deleting an image object can fail after the row is updated. The orphan stays in the bucket; logged, not retried.                                                                               | cp-images |
| Reads are personal data (user, announcement, time). They cascade on user deletion and are only exposed as counts.                                                                              | cp-model  |
| `s3.autharie.fr` exposes RustFS publicly. The announcement bucket gets no public policy; images only leave through the control plane.                                                          | cp-images |

Verify (exit)

```
# autharie/autharie
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
make test
REQUIRE_DATABASE_URL=1 make test-integration
make openapi && git diff --exit-code openapi.json

# autharie/console
pnpm tsc -b && pnpm test && pnpm lint
```

Amendments

- Amended: 2026-12-07 the OpenAPI schemas are named `AnnouncementPoint`, `AnnouncementAction`, `AnnouncementActionTarget` and `AnnouncementAudience`: `Action` and `ActionTarget` already name the data plane action schemas.
- Amended: 2026-12-07 organisations are archived (`deleted_at`), not only deleted. An archived organisation counts as lost for J3, and an audience naming an unknown or archived organisation is refused with `400 audience.organisation_ids`.
- Amended: 2026-12-07 an announcement only counts as unread when it was published after the caller's account was created, as in v1. It is still listed.
- Amended: 2026-12-07 J1 lives in one SQL function, `announcement_reaches(announcement, reader, at)`, used by the list, the unread count and the three read writes.
- Amended: 2026-12-07 the trail gains `announcement.scheduled` and `announcement.unpublished`. The console's trail adapter must learn both in `ui-reader`.
- Amended: 2026-12-07 `image_path` and the three image routes ship with `cp-images`; `cp-model` does not answer them yet.
- Amended: 2026-12-07 `AnnouncementImageStore::get` hands back the stored bytes and the domain reads their format again: the content type of an answer never comes from the store. The port takes an `ImageBytes` on `put`.
- Amended: 2026-12-07 `AnnouncementError` also gains `ImageNotFound`: a key nothing is stored under, or one that is not 32 lowercase hex characters, answers `404`.
- Amended: 2026-12-07 `GET /announcement-images/{key}` does not look the key up in the database. After a second upload the first path answers `404` because its object is deleted; see ADR 0016 for the case where that deletion fails.
- Amended: 2026-12-07 `ANNOUNCEMENT_IMAGE_BUCKET` defaults to `autharie-announcements`, like `OBJECT_STORE_BUCKET` has a default. Naming the archive bucket is refused and switches images off.
- Amended: 2026-12-07 without a bucket, `PUT …/image` and `GET /announcement-images/{key}` answer `503`. `DELETE …/image` still detaches the image from the announcement.
- Amended: 2026-12-07 a store that is configured and does not answer is a `500`, logged, like any other failing dependency. `503` only means images are switched off.
- Amended: 2026-12-07 the trail gains `announcement.image_set` (with the content type and the weight) and `announcement.image_removed`. Removing an image an announcement does not have writes nothing. The console's trail adapter must learn both in `ui-reader`.
- Amended: 2026-12-07 the upload route accepts a body up to 4 MB so that the 2 MB refusal is the domain's and reads like the others; a body past 4 MB is cut by the server with the same `413`.
- Amended: 2026-12-07 `ui-reader` also carries the Platform list (state, audience, views, clicks) and its Publish, Unpublish and Delete actions, so `@spec-ann2-26` is covered there: the regenerated client no longer types the v1 page. Until `ui-editor`, "New announcement" writes a draft for everyone with one point and an optional link, and there is no Edit.
- Amended: 2026-12-07 a page slug is `organisation`, `deployment` or `identity`, then a tab of that space, then a sub-page when the tab has some (`organisation.settings.billing`, `deployment.observability.logs`, `identity.branding.theme`). The registry is read from the console's own navigation tables.
- Amended: 2026-12-07 the important dialog shows what the first unread answer of a page load carries. Later answers of the same load never open it.
- Amended: 2026-12-07 the console has no DOM test tooling. `@spec-ann2-20` is tested on the card's static markup, `@spec-ann2-21` on the rule that picks the announcement to show, `@spec-ann2-22` on the registry. That closing the dialog calls `seen` is not covered by a test.
