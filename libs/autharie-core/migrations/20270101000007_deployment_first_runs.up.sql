CREATE TABLE deployment_first_runs (
    deployment_id UUID PRIMARY KEY,
    first_running_at TIMESTAMPTZ NOT NULL
);

INSERT INTO deployment_first_runs (deployment_id, first_running_at)
SELECT d.id, COALESCE(
    (SELECT MIN(c.checked_at)
     FROM deployment_reachability_checks c
     WHERE c.deployment_id = d.id AND c.reachable),
    d.created_at
)
FROM deployments d
WHERE d.status IN ('successful', 'maintenance', 'upgrade_required', 'upgrading', 'stopped')
   OR EXISTS (
       SELECT 1
       FROM deployment_reachability_checks c
       WHERE c.deployment_id = d.id AND c.reachable
   );

INSERT INTO deployment_first_runs (deployment_id, first_running_at)
SELECT s.deployment_id, MIN(s.starts_at)
FROM billing_subscriptions s
WHERE NOT EXISTS (SELECT 1 FROM deployments d WHERE d.id = s.deployment_id)
GROUP BY s.deployment_id
HAVING bool_and(s.end_reason IS DISTINCT FROM 'build_failure')
ON CONFLICT (deployment_id) DO NOTHING;
