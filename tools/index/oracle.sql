-- Run as the HRD_FINGER owner after DBA approval. Enterprise Edition only:
-- ONLINE keeps inserts running while the index builds. No data is changed.
WHENEVER SQLERROR EXIT FAILURE ROLLBACK
SET PAGESIZE 100 LINESIZE 200 FEEDBACK ON

PROMPT === 1. Pre-check (read-only)
SELECT banner_full FROM v$version WHERE ROWNUM = 1;
SELECT USER AS schema_user FROM dual;
SELECT segment_name, ROUND(bytes / 1048576) AS mb FROM user_segments
WHERE segment_name = 'HRD_FINGER';
SELECT i.index_name, c.column_position, c.column_name
FROM user_indexes i JOIN user_ind_columns c ON c.index_name = i.index_name
WHERE i.table_name = 'HRD_FINGER' ORDER BY i.index_name, c.column_position;
BEGIN
    FOR r IN (SELECT 1 FROM user_tables WHERE table_name = 'HRD_FINGER' HAVING COUNT(*) = 0) LOOP
        RAISE_APPLICATION_ERROR(-20001, 'HRD_FINGER is not owned by this user');
    END LOOP;
    FOR r IN (SELECT 1 FROM user_ind_columns
              WHERE table_name = 'HRD_FINGER' AND column_position = 1
                AND column_name = 'IDKARYAWAN') LOOP
        RAISE_APPLICATION_ERROR(-20002, 'An index leading with IDKARYAWAN already exists');
    END LOOP;
END;
/

PROMPT === 2. Create
-- Fail fast instead of queueing behind a long transaction on HRD_FINGER.
ALTER SESSION SET DDL_LOCK_TIMEOUT = 10;
CREATE INDEX HRD_FINGER_IDK_ABS_IX ON HRD_FINGER (IDKARYAWAN, ABSENSI) ONLINE;

PROMPT === 3. Verify
SELECT index_name, status, num_rows, distinct_keys, last_analyzed FROM user_indexes
WHERE index_name = 'HRD_FINGER_IDK_ABS_IX';
-- Expect INDEX RANGE SCAN on HRD_FINGER_IDK_ABS_IX, not TABLE ACCESS FULL.
EXPLAIN PLAN SET STATEMENT_ID = 'HRIS_IX' FOR
SELECT 1 FROM HRD_FINGER f
WHERE f.IDKARYAWAN = :pid AND f.ABSENSI = TO_TIMESTAMP(:stamp, 'YYYY-MM-DD HH24:MI:SS');
SELECT * FROM TABLE(DBMS_XPLAN.DISPLAY(NULL, 'HRIS_IX', 'BASIC +PREDICATE'));
ROLLBACK;
