# Database Migrations

This directory contains SQL migrations for the Autharie Core database schema.

## Prerequisites

Install sqlx-cli:

```bash
cargo install sqlx-cli --no-default-features --features postgres
```

## Setup

Set your database URL:

```bash
export DATABASE_URL="postgres://username:password@localhost/autharie"
```

## Running Migrations

### Apply all pending migrations

```bash
sqlx migrate run
```

### Revert the last migration

```bash
sqlx migrate revert
```

### Check migration status

```bash
sqlx migrate info
```

## Creating New Migrations

```bash
sqlx migrate add <migration_name>
```

This will create two files:
- `<timestamp>_<migration_name>.up.sql` - Applied when running migrations
- `<timestamp>_<migration_name>.down.sql` - Applied when reverting migrations

## Removing a table or a column

Expand, then contract: a `DROP` ships one release after the code that used the
name is gone.

The migration runs before the new control plane starts, and the previous one
keeps serving until the new one is ready. Every migration therefore has to work
with the code of the previous release. Dropping a column that code still reads
turns its queries into errors for as long as the rollout lasts, and longer if
the new version never becomes ready.

1. Release the code that no longer uses the table or the column. A column it
   stops writing needs to be nullable or to have a default first.
2. Wait until that release runs in production. Merged is not enough: two
   changes merged close together can reach production as one.
3. Drop the table or the column in a new migration.

A rename is a drop as well: add the new name, move the code to it, and drop the
old one later.

CI runs `scripts/check-migration-drops.py` on every pull request that adds a
migration. It fails when the change drops a name and also removes uses of that
name from `libs/` or `apps/`. It does not see renames, nor whether step 2 was
respected. When the name was never read by a released version, say so in the
migration and the check lets it through:

```sql
-- drop-is-safe: the column was added and removed between two releases
```

## Migrations

### 20260106000001 - Create organisations table

Creates the main `organisations` table with:
- Core fields: id, name, slug, owner_id
- Status tracking: status, deleted_at
- Plan and limits: plan, max_instances, max_users, max_storage_gb
- Timestamps: created_at, updated_at, deleted_at
- Indices for performance on common queries

### 20260106000002 - Create organisation_members table

Creates the `organisation_members` table for tracking organisation memberships with:
- Composite primary key: (organisation_id, user_id)
- Foreign key to organisations table with CASCADE delete
- Role-based access control (owner, admin, member, viewer)
- Created timestamp

## Database Schema

After running all migrations, your database will have:

```
organisations
├── id (UUID, PK)
├── name (VARCHAR(100))
├── slug (VARCHAR(50), UNIQUE)
├── owner_id (UUID)
├── status (VARCHAR(20))
├── plan (VARCHAR(20))
├── max_instances (INTEGER)
├── max_users (INTEGER, nullable)
├── max_storage_gb (INTEGER)
├── created_at (TIMESTAMPTZ)
├── updated_at (TIMESTAMPTZ)
└── deleted_at (TIMESTAMPTZ, nullable)

organisation_members
├── organisation_id (UUID, FK, PK)
├── user_id (UUID, PK)
├── role (VARCHAR(50))
└── created_at (TIMESTAMPTZ)
```

## Notes

- The `max_users` column is nullable to support unlimited users for Enterprise plans
- The `deleted_at` column implements soft deletes
- Organisations are never hard-deleted to maintain referential integrity
- The `organisation_members` table uses CASCADE delete when an organisation is deleted
