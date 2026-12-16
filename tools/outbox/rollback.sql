\set ON_ERROR_STOP on
\if :{?source_schema}
\else
  \set source_schema public
\endif
-- Remove only capture objects. Leave all events, claims and recovery metadata intact.
BEGIN;
SET LOCAL lock_timeout='5s';
DROP TRIGGER IF EXISTS trg_hris_attendance ON :"source_schema".checkinout;
DROP FUNCTION IF EXISTS hris_agent.capture_attendance();
COMMIT;
