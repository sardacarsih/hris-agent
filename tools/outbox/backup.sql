-- Read-only. Simpan definisi trigger, fungsi dan indeks checkinout sebelum install.sql.
-- psql -X -v source_schema=public -o woowtime_triggers.sql -f tools/outbox/backup.sql
\set ON_ERROR_STOP on
-- Tanpa tag perintah agar berkas -o dapat dijalankan ulang sebagai skrip pemulihan.
\set QUIET on
\set source_schema :source_schema
SELECT coalesce(nullif(:'source_schema',':source_schema'),'public') AS source_schema \gset
\pset tuples_only on
\pset format unaligned
BEGIN READ ONLY;
SELECT '-- ' || current_database() || ' | ' || version() || ' | ' || now();
-- Fungsi trigger, termasuk fungsi trg_checkinout01 yang menyalin ke checkinout1.
SELECT DISTINCT ON (p.oid) pg_get_functiondef(p.oid) || ';'
FROM pg_trigger t JOIN pg_proc p ON p.oid=t.tgfoid
WHERE t.tgrelid=format('%I.checkinout',:'source_schema')::regclass AND NOT t.tgisinternal;
SELECT pg_get_triggerdef(t.oid) || ';' ||
       CASE t.tgenabled WHEN 'D' THEN E'\n' || format('ALTER TABLE %I.checkinout DISABLE TRIGGER %I;',:'source_schema',t.tgname) ELSE '' END
FROM pg_trigger t
WHERE t.tgrelid=format('%I.checkinout',:'source_schema')::regclass AND NOT t.tgisinternal
ORDER BY t.tgname;
SELECT pg_get_indexdef(indexrelid) || ';' FROM pg_index
WHERE indrelid=format('%I.checkinout',:'source_schema')::regclass;
ROLLBACK;
