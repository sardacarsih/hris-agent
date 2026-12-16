-- Catch events missing from the current and preceding WIB days. Never
-- promote a correction to a new insert. PostgreSQL takes one statement snapshot.
INSERT INTO hris_agent.attendance_outbox(operation,userid,checktime,checktype,event_day)
SELECT DISTINCT 'INSERT',c.userid::text,c.checktime,c.checktype::text,c.checktime::date
FROM checkinout c
WHERE c.checktime>=current_date-1 AND c.checktime<current_date+1
 AND coalesce(trim(c.userid::text),'')<>''
 AND NOT EXISTS (SELECT 1 FROM hris_agent.attendance_outbox o
     WHERE o.checktime=c.checktime AND o.userid=c.userid::text
       AND o.checktype IS NOT DISTINCT FROM c.checktype::text)
