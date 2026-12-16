-- Read-only. Ekspor absensi Woowtime hari aktivasi dan sehari sebelumnya.
-- psql -X -v day=2026-12-16 -o woowtime.csv -f tools/reconcile/woowtime.sql
\set ON_ERROR_STOP on
-- Tanpa tag perintah (BEGIN, SET) agar berkas -o hanya berisi CSV.
\set QUIET on
BEGIN READ ONLY;
-- Agent memperlakukan waktu sebagai WIB.
SET LOCAL TIME ZONE 'Asia/Jakarta';
COPY (
  SELECT trim(userid::text) AS userid,
         to_char(date_trunc('second', checktime), 'YYYY-MM-DD HH24:MI:SS') AS checktime
  FROM checkinout
  WHERE checktime >= :'day'::date - 1 AND checktime < :'day'::date + 1
  ORDER BY 2, 1
) TO STDOUT WITH CSV HEADER;
ROLLBACK;
