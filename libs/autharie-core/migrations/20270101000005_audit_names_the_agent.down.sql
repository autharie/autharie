ALTER TABLE fleet_audit_log
    DROP COLUMN actor_agent_client_id;

ALTER TABLE audit_log
    DROP COLUMN actor_agent_client_id;
