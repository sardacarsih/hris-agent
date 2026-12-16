\set ON_ERROR_STOP on
BEGIN READ ONLY;
\ir ../../sql/outbox_check.sql
\if :ROW_COUNT
  \echo Outbox verified
\else
  \echo ERROR invalid trigger, privileges or schema
  SELECT 1/0;
\endif
SELECT status,COUNT(*),min(created_at) FROM hris_agent.attendance_outbox GROUP BY status;
SELECT pg_notification_queue_usage();
ROLLBACK;
