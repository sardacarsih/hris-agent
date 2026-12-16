\set ON_ERROR_STOP on
\if :{?source_schema}
\else
  \set source_schema public
\endif
BEGIN;
SET LOCAL lock_timeout='5s';
ALTER TABLE :"source_schema".checkinout DISABLE TRIGGER trg_hris_attendance;
COMMIT;
