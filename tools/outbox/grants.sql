\set ON_ERROR_STOP on
\set source_schema :source_schema
SELECT coalesce(nullif(:'source_schema',':source_schema'),'public') AS source_schema \gset
-- psql -v agent_role=... ; run with an existing non-owner role.
BEGIN;
GRANT USAGE ON SCHEMA hris_agent, :"source_schema" TO :"agent_role";
GRANT SELECT ON :"source_schema".checkinout,hris_agent.source TO :"agent_role";
GRANT SELECT,INSERT,UPDATE,DELETE ON hris_agent.attendance_outbox TO :"agent_role";
GRANT USAGE ON SEQUENCE hris_agent.attendance_outbox_event_id_seq TO :"agent_role";
COMMIT;
