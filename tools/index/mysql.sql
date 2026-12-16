-- Run on the HRIS MySQL schema after DBA approval. Online DDL keeps reads and
-- writes running; only short metadata locks are taken at start and end.
-- The index is NOT unique, so HRIS Agent keeps its DELETE + INSERT path and
-- other writers to hrd_absensi are unaffected. The mysql client stops at the
-- first error when it reads a file.

-- 1. Pre-check (read-only)
SELECT VERSION() AS version;
SELECT ENGINE, TABLE_ROWS, ROUND(DATA_LENGTH / 1048576) AS data_mb,
       ROUND(INDEX_LENGTH / 1048576) AS index_mb
FROM information_schema.TABLES
WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = 'hrd_absensi';
SELECT INDEX_NAME, NON_UNIQUE, SEQ_IN_INDEX, COLUMN_NAME
FROM information_schema.STATISTICS
WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = 'hrd_absensi'
ORDER BY INDEX_NAME, SEQ_IN_INDEX;

-- 2. Create. Fail fast instead of queueing behind a long transaction.
SET SESSION lock_wait_timeout = 10;
ALTER TABLE hrd_absensi
    ADD INDEX idx_hrd_absensi_unit_tanggal_id (IDDATA, TANGGAL, ABSENID),
    ALGORITHM = INPLACE, LOCK = NONE;

-- 3. Verify. Expect type=ref on idx_hrd_absensi_unit_tanggal_id, not ALL.
SHOW INDEX FROM hrd_absensi;
EXPLAIN SELECT ABSENID FROM hrd_absensi
WHERE IDDATA = 'KANPUS' AND TANGGAL = '16-12-2026' AND ABSENID IN ('0-KANPUS');
EXPLAIN DELETE FROM hrd_absensi
WHERE IDDATA = 'KANPUS' AND TANGGAL = '16-12-2026' AND ABSENID IN ('0-KANPUS');
