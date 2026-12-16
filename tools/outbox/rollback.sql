\set ON_ERROR_STOP on
\set source_schema :source_schema
SELECT coalesce(nullif(:'source_schema',':source_schema'),'public') AS source_schema \gset
-- Remove only capture objects. Leave all events, claims and recovery metadata intact.
BEGIN;
SET LOCAL lock_timeout='5s';
DROP TRIGGER IF EXISTS trg_hris_attendance ON :"source_schema".checkinout;
DROP FUNCTION IF EXISTS hris_agent.capture_attendance();
COMMIT;
