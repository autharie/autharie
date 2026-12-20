CREATE TABLE deployment_first_runs (
    deployment_id UUID PRIMARY KEY,
    first_running_at TIMESTAMPTZ NULL
);

INSERT INTO deployment_first_runs (deployment_id, first_running_at)
SELECT d.id,
       (SELECT MIN(c.checked_at)
        FROM deployment_reachability_checks c
        WHERE c.deployment_id = d.id AND c.reachable)
FROM deployments d
WHERE d.status IN ('successful', 'maintenance', 'upgrade_required', 'upgrading', 'stopped')
   OR EXISTS (
       SELECT 1
       FROM deployment_reachability_checks c
       WHERE c.deployment_id = d.id AND c.reachable
   );

INSERT INTO deployment_first_runs (deployment_id, first_running_at)
SELECT s.deployment_id, NULL
FROM billing_subscriptions s
LEFT JOIN deployments d ON d.id = s.deployment_id
WHERE d.id IS NULL OR d.status IN ('deleting', 'deleted', 'failed')
GROUP BY s.deployment_id
HAVING bool_and(s.end_reason IS DISTINCT FROM 'build_failure')
   AND MAX(COALESCE(s.ends_at, now())) - MIN(s.starts_at) >= INTERVAL '1 day'
ON CONFLICT (deployment_id) DO NOTHING;
