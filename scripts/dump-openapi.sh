#!/usr/bin/env bash
# Writes the OpenAPI document of the control plane API to openapi.json.
#
# The document is committed: it is the contract with the console, which lives
# in its own repository (github.com/autharie/console) and generates its client
# from it. A diff on it is the readable summary of an API change.
#
# The `the_committed_openapi_document_is_up_to_date` test fails when it is
# stale.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DOCUMENT="${REPO_ROOT}/openapi.json"

# No database, no server, no port: the document is a pure function of the
# handler annotations. SQLX_OFFLINE keeps the query cache from wanting one.
SQLX_OFFLINE=true cargo run -q -p autharie-api --example dump-openapi > "${DOCUMENT}"

CHANGE="$(git -C "${REPO_ROOT}" diff --stat -- openapi.json | tail -1)"
echo "✅ openapi.json ${CHANGE:-unchanged}"
