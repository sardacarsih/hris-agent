-- psql, representative staging connection. ANALYZE runs each SELECT.
BEGIN READ ONLY;
SET LOCAL statement_timeout='60s';
SELECT current_database(), current_schema(), current_setting('TimeZone');
SELECT attname, format_type(atttypid,atttypmod) AS data_type
FROM pg_attribute WHERE attrelid='checkinout'::regclass AND attnum>0 AND NOT attisdropped;
SELECT reltuples AS estimated_rows, pg_total_relation_size(oid) AS total_bytes
FROM pg_class WHERE oid='checkinout'::regclass;
SELECT pg_get_indexdef(indexrelid) FROM pg_index WHERE indrelid='checkinout'::regclass;

EXPLAIN (ANALYZE,BUFFERS,VERBOSE)
SELECT userid::text,checktime::timestamp,COALESCE(checktype::text,'')
FROM checkinout WHERE checktime>=CURRENT_DATE AND checktime<CURRENT_DATE+1
ORDER BY checktime,userid;
EXPLAIN (ANALYZE,BUFFERS,VERBOSE)
SELECT c.userid::text,c.checktime::timestamp,COALESCE(c.checktype::text,'')
FROM checkinout c WHERE c.checktime>=GREATEST(CURRENT_DATE::timestamp,LOCALTIMESTAMP-interval '15 minutes')
AND c.checktime<CURRENT_DATE+1 ORDER BY c.checktime,c.userid;
EXPLAIN (ANALYZE,BUFFERS)
SELECT COUNT(*) FROM checkinout WHERE checktime>=date_trunc('month',LOCALTIMESTAMP)
AND checktime<date_trunc('month',LOCALTIMESTAMP)+interval '1 month';
EXPLAIN (ANALYZE,BUFFERS)
SELECT c.userid::text,c.checktime::timestamp,COALESCE(c.checktype::text,'')
FROM checkinout c WHERE c.checktime>=date_trunc('month',LOCALTIMESTAMP)
AND c.checktime<date_trunc('month',LOCALTIMESTAMP)+interval '1 month'
ORDER BY c.checktime,c.userid;
ROLLBACK;
