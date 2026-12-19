-- An agent acts with a token exchanged from an operator's or a user's own, so
-- the entry already names that person. Without a column for the agent it also
-- reads as though they typed the change themselves.
--
-- Free text, not a foreign key, like `actor_client_id`: a client id names a
-- caller in the identity provider, not a row this database owns. Set only on
-- the entries a human's identity is recorded on; a system entry has no
-- delegation to name.
ALTER TABLE fleet_audit_log
    ADD COLUMN actor_agent_client_id TEXT,
    ADD CONSTRAINT fleet_audit_log_agent_acts_for_an_operator
        CHECK (actor_agent_client_id IS NULL OR actor_type = 'operator');

ALTER TABLE audit_log
    ADD COLUMN actor_agent_client_id TEXT,
    ADD CONSTRAINT audit_log_agent_acts_for_a_user
        CHECK (actor_agent_client_id IS NULL OR actor_type = 'user');
