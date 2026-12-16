\set ON_ERROR_STOP on
-- One reviewed INSERT only. Never rewrite a correction into a source punch.
-- Pass -v event_id=... after resolving the cause and checking both destinations.
BEGIN;
WITH retried AS (
UPDATE hris_agent.attendance_outbox SET status='RETRY',available_at=now(),error_code=NULL
WHERE event_id=:'event_id'::bigint AND status='FAILED' AND operation='INSERT'
  AND userid IS NOT NULL AND trim(userid)<>'' AND checktime IS NOT NULL AND isfinite(checktime)
RETURNING event_id,status
)
SELECT event_id,status,pg_notify(channel,'') FROM retried CROSS JOIN hris_agent.source;
COMMIT;
