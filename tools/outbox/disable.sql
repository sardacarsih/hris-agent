\set ON_ERROR_STOP on
\set source_schema :source_schema
SELECT coalesce(nullif(:'source_schema',':source_schema'),'public') AS source_schema \gset
BEGIN;
SET LOCAL lock_timeout='5s';
ALTER TABLE :"source_schema".checkinout DISABLE TRIGGER trg_hris_attendance;
COMMIT;
