SELECT s.stream_id::text AS stream_id, s.channel, current_setting('server_version_num')::int AS server_version_num
FROM hris_agent.source s JOIN pg_trigger t ON t.tgrelid=s.source_table
JOIN pg_proc f ON f.oid=t.tgfoid
WHERE s.source_table='checkinout'::regclass
  AND t.tgname='trg_hris_attendance' AND t.tgenabled IN ('O','A') AND t.tgtype=29
  AND t.tgargs=convert_to(s.channel,'UTF8') || decode('00','hex')
  AND t.tgfoid='hris_agent.capture_attendance()'::regprocedure AND f.prosecdef
  AND has_schema_privilege('hris_agent','USAGE')
  AND has_table_privilege(s.source_table,'SELECT')
  AND has_table_privilege('hris_agent.attendance_outbox','SELECT')
  AND has_table_privilege('hris_agent.attendance_outbox','INSERT')
  AND has_table_privilege('hris_agent.attendance_outbox','UPDATE')
  AND has_table_privilege('hris_agent.attendance_outbox','DELETE')
  -- Serial columns need USAGE for reconciliation. Original identity columns do not.
  AND (NOT EXISTS (
      SELECT 1 FROM pg_attrdef d JOIN pg_attribute a ON a.attrelid=d.adrelid AND a.attnum=d.adnum
      WHERE d.adrelid='hris_agent.attendance_outbox'::regclass AND a.attname='event_id'
  ) OR has_sequence_privilege(pg_get_serial_sequence('hris_agent.attendance_outbox','event_id'),'USAGE'))
\gset
