\set ON_ERROR_STOP on
-- One reviewed INSERT only. Never rewrite a correction into a source punch.
-- Pass -v event_id=... after resolving the cause and checking both destinations.
BEGIN;
UPDATE hris_agent.attendance_outbox SET status='RETRY',available_at=now(),error_code=NULL
WHERE event_id=:'event_id'::bigint AND status='FAILED' AND operation='INSERT'
  AND userid IS NOT NULL AND trim(userid)<>'' AND checktime IS NOT NULL AND isfinite(checktime)
RETURNING event_id,status;
\if :ROW_COUNT
  SELECT pg_notify(channel,'') FROM hris_agent.source;
\else
  \echo No eligible event
\endif
COMMIT;
