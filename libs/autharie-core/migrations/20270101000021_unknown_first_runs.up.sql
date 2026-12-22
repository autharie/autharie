-- The first runs were filled in from the reachability checks, which are kept
-- for 31 days. For a deployment older than that, the date is the one of the
-- oldest check left rather than the one of its first run: it is unknown.
UPDATE deployment_first_runs f
SET first_running_at = NULL
FROM deployments d, _sqlx_migrations filled
WHERE d.id = f.deployment_id
  AND filled.version = 20270101000007
  AND f.first_running_at <= filled.installed_on
  AND d.created_at < filled.installed_on - INTERVAL '31 days';
