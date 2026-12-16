\set ON_ERROR_STOP on
BEGIN READ ONLY;
\ir ../../sql/outbox_check.sql
-- The shared check requires exactly one matching source (psql 9.3+).
SELECT :'stream_id' AS verified_stream, :'channel' AS verified_channel, :server_version_num AS version_num;
SELECT status,COUNT(*),min(created_at) FROM hris_agent.attendance_outbox GROUP BY status;
ROLLBACK;
