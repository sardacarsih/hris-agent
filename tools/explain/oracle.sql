-- Run as the table owner in staging. For synonyms inspect the actual owner's ALL_* views.
SELECT table_name,num_rows,blocks,last_analyzed FROM user_tables
WHERE table_name IN ('HRD_FINGER','HRD_KARYAWAN','HRD_IZIN','HRD_LIBURNASIONAL');
SELECT table_name,column_name,data_type,data_length,nullable FROM user_tab_columns
WHERE table_name IN ('HRD_FINGER','HRD_KARYAWAN','HRD_IZIN','HRD_LIBURNASIONAL')
ORDER BY table_name,column_id;
SELECT i.table_name,i.index_name,i.uniqueness,i.status,c.column_position,c.column_name
FROM user_indexes i JOIN user_ind_columns c ON i.index_name=c.index_name
WHERE i.table_name IN ('HRD_FINGER','HRD_KARYAWAN','HRD_IZIN','HRD_LIBURNASIONAL')
ORDER BY i.table_name,i.index_name,c.column_position;

-- Potentially expensive. Return only totals, without employee identifiers.
SELECT COUNT(*) duplicate_groups FROM (
    SELECT IDKARYAWAN,ABSENSI FROM HRD_FINGER
    GROUP BY IDKARYAWAN,ABSENSI HAVING COUNT(*)>1
);
-- Requires access to Oracle performance views. Use an existing cursor from staging.
SELECT sql_id,child_number,executions,rows_processed,buffer_gets,elapsed_time
FROM v$sql WHERE parsing_schema_name=USER AND (
    UPPER(sql_text) LIKE 'INSERT INTO HRD_FINGER%'
    OR UPPER(sql_text) LIKE 'WITH DATERANGE%'
    OR UPPER(sql_text) LIKE 'SELECT TRIM(CAST(%HRD_KARYAWAN%');
-- Bind :sql_id and :child_number in the SQL client before executing the next SELECT.
SELECT * FROM TABLE(DBMS_XPLAN.DISPLAY_CURSOR(:sql_id,:child_number,'ALLSTATS LAST +PREDICATE'));
