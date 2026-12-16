\set ON_ERROR_STOP on
\if :{?source_schema}
\else
  \set source_schema public
\endif
-- psql -v agent_role=... ; run with an existing non-owner role.
BEGIN;
GRANT USAGE ON SCHEMA hris_agent, :"source_schema" TO :"agent_role";
GRANT SELECT ON :"source_schema".checkinout,hris_agent.source TO :"agent_role";
GRANT SELECT,INSERT,UPDATE,DELETE ON hris_agent.attendance_outbox TO :"agent_role";
COMMIT;
