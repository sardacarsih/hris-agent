\set ON_ERROR_STOP on
\if :{?source_schema}
\else
  \set source_schema public
\endif
\if :{?channel}
\else
  \set channel hris_attendance
\endif
-- One-time DBA migration, PostgreSQL 13+. Do not overwrite an unrelated schema.
BEGIN;
SET LOCAL lock_timeout='5s';
SET LOCAL search_path=pg_catalog;
CREATE SCHEMA hris_agent;
REVOKE ALL ON SCHEMA hris_agent FROM PUBLIC;
CREATE TABLE hris_agent.source (
 singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton),
 stream_id uuid NOT NULL DEFAULT gen_random_uuid(),
 source_table regclass NOT NULL,
 channel text NOT NULL CHECK(channel ~ '^[a-z_][a-z0-9_]{0,62}$'),
 installed_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
INSERT INTO hris_agent.source(source_table,channel)
VALUES (format('%I.checkinout',:'source_schema')::regclass, :'channel');
DO $$
BEGIN
 IF NOT EXISTS (SELECT 1 FROM pg_attribute a JOIN hris_agent.source s ON s.source_table=a.attrelid
    WHERE a.attname='checktime' AND NOT a.attisdropped AND a.atttypid IN ('timestamp'::regtype,'timestamptz'::regtype)) THEN
   RAISE EXCEPTION 'Expected timestamp or timestamptz for checktime';
 END IF;
END $$;

-- Preserve the original timestamp type, precision and instant. Retain invalid
-- source values for review instead of rejecting a nullable vendor column.
CREATE TABLE hris_agent.attendance_outbox AS
 SELECT userid::text,checktime,checktype::text,
        userid::text AS old_userid,checktime AS old_checktime,checktype::text AS old_checktype
 FROM :"source_schema".checkinout WITH NO DATA;
ALTER TABLE hris_agent.attendance_outbox
 ADD event_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
 ADD operation text NOT NULL CHECK(operation IN ('INSERT','UPDATE','DELETE')),
 ADD event_day date,
 ADD status text NOT NULL DEFAULT 'PENDING' CHECK(status IN ('PENDING','PROCESSING','RETRY','DONE','FAILED')),
 ADD retry_count integer NOT NULL DEFAULT 0,
 ADD created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 ADD available_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 ADD claimed_at timestamptz,
 ADD claim_token uuid,
 ADD processed_at timestamptz,
 ADD error_code varchar(100),
 ADD outcome text,
 ADD CONSTRAINT valid_lease CHECK ((status='PROCESSING') = (claim_token IS NOT NULL AND claimed_at IS NOT NULL));
CREATE INDEX idx_hris_outbox_pending ON hris_agent.attendance_outbox(available_at,event_id)
 WHERE status IN ('PENDING','RETRY');
CREATE INDEX idx_hris_outbox_processing ON hris_agent.attendance_outbox(claimed_at) WHERE status='PROCESSING';
CREATE INDEX idx_hris_outbox_done ON hris_agent.attendance_outbox(processed_at) WHERE status='DONE';
CREATE INDEX idx_hris_outbox_order ON hris_agent.attendance_outbox(userid,event_day,event_id) WHERE status <> 'DONE';
CREATE INDEX idx_hris_outbox_corrections ON hris_agent.attendance_outbox(old_userid,old_checktime)
 WHERE status='FAILED' AND operation<>'INSERT';
CREATE INDEX idx_hris_outbox_source ON hris_agent.attendance_outbox(checktime,userid);
CREATE INDEX idx_hris_outbox_created ON hris_agent.attendance_outbox(created_at);
CREATE INDEX idx_hris_outbox_failed ON hris_agent.attendance_outbox(created_at) WHERE status='FAILED';

CREATE FUNCTION hris_agent.capture_attendance() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog SET timezone='Asia/Jakarta'
AS $$
BEGIN
 IF TG_OP='UPDATE' AND (OLD.userid::text, OLD.checktime, OLD.checktype::text)
    IS NOT DISTINCT FROM (NEW.userid::text, NEW.checktime, NEW.checktype::text) THEN
    RETURN NULL;
 END IF;
 IF TG_OP='INSERT' THEN
    INSERT INTO hris_agent.attendance_outbox(operation,userid,checktime,checktype,event_day,status,error_code)
    SELECT TG_OP,NEW.userid::text,NEW.checktime,NEW.checktype::text,NEW.checktime::date,
        CASE WHEN valid THEN 'PENDING' ELSE 'FAILED' END, CASE WHEN NOT valid THEN 'INVALID_SOURCE' END
    FROM (SELECT COALESCE(trim(NEW.userid::text),'')<>'' AND NEW.checktime IS NOT NULL AND isfinite(NEW.checktime) AS valid) v;
 ELSE
    INSERT INTO hris_agent.attendance_outbox(operation,userid,checktime,checktype,event_day,
         old_userid,old_checktime,old_checktype,status,error_code)
    VALUES(TG_OP,NEW.userid::text,NEW.checktime,NEW.checktype::text,COALESCE(NEW.checktime,OLD.checktime)::date,
         OLD.userid::text,OLD.checktime,OLD.checktype::text,'FAILED','CORRECTION_REVIEW');
 END IF;
 PERFORM pg_notify(TG_ARGV[0],'');
 RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION hris_agent.capture_attendance() FROM PUBLIC;
CREATE TRIGGER trg_hris_attendance
 AFTER INSERT OR UPDATE OR DELETE ON :"source_schema".checkinout
 FOR EACH ROW EXECUTE FUNCTION hris_agent.capture_attendance(:'channel');
COMMIT;
