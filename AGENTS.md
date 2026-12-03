# Repository Guidelines

## Project Structure & Module Organization
This repository is the Autharie control plane. The web console (github.com/autharie/console),
the data plane (operator, Herald, Genesis), the MCP servers and the Android client live in
their own repositories.

- `apps/control-plane/`: the control plane binary
- `libs/`: its crates (domain, API, persistence, auth, cloud and billing adapters)
- `charts/autharie-control-plane/`: its Helm chart
- `deploy/`: production manifests and the local FerrisKey realm (Terraform)
- `scripts/`: helper scripts (`dump-openapi.sh`, `bootstrap-ferriskey.sh`, `invite-user.sh`)
- `openapi.json`: the API contract the console generates its client from
- `.sqlx/`: SQLx query metadata for Rust build/tests

## Build, Test, and Development Commands
- Rust workspace
  - `make build` → `cargo build --workspace`
  - `make test` → runs Rust tests via `cargo nextest run`
  - `make test-integration` → the tests that need a real Postgres
  - `make openapi` → refresh `openapi.json` after changing an API handler

## Coding Style & Naming Conventions
- Rust: `cargo fmt` formatting; follow Rust module conventions in `libs/`.
- Names: `snake_case` for Rust modules and functions.

## Testing Guidelines
- Rust: use `cargo nextest run` (workspace-wide); unit tests live alongside modules.
- Rules that live in SQL are tested against a real Postgres, in `libs/autharie-postgres/tests/`.
  They skip themselves when `DATABASE_URL` is unset, so run `make test-integration`
  rather than assuming `make test` covered them. Set `REQUIRE_DATABASE_URL=1` to
  turn that skip into a failure, as CI does.
- When changing SQLx queries, keep `.sqlx/` updated: `cargo sqlx prepare --workspace -- --all-targets`.

## Commit & Pull Request Guidelines
- Commits follow conventional prefixes (`feat:`, `fix:`, `refactor:`, `test:`); keep messages short and scoped.
- PRs should include:
  - concise description of changes
  - linked issue (if any)
  - note on tests run (e.g., `make test`, `cargo clippy`)

## Security & Configuration Notes
- Local config is read from `.env`.
- Never commit secrets; use environment variables for auth/DB settings.
