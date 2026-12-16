\set ON_ERROR_STOP on
\set source_schema :source_schema
SELECT coalesce(nullif(:'source_schema',':source_schema'),'public') AS source_schema \gset
BEGIN READ ONLY;
SELECT current_database(),version(),current_setting('TimeZone'),current_user;
SELECT table_schema,column_name,data_type,datetime_precision,is_nullable
FROM information_schema.columns WHERE table_schema=:'source_schema' AND table_name='checkinout';
SELECT indexname,indexdef FROM pg_indexes WHERE schemaname=:'source_schema' AND tablename='checkinout';
SELECT conname,pg_get_constraintdef(oid) FROM pg_constraint
WHERE conrelid=format('%I.checkinout',:'source_schema')::regclass;
SELECT tgname,tgenabled,pg_get_triggerdef(oid) FROM pg_trigger
WHERE tgrelid=format('%I.checkinout',:'source_schema')::regclass AND NOT tgisinternal;
SELECT has_table_privilege(format('%I.checkinout',:'source_schema'),'TRIGGER') AS can_install,
       has_table_privilege(format('%I.checkinout',:'source_schema'),'SELECT') AS can_read,
       has_database_privilege(current_database(),'CREATE') AS can_create_schema;
ROLLBACK;
