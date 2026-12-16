-- Removes only the index created by tools/index/mysql.sql. Data is untouched.
SET SESSION lock_wait_timeout = 10;
ALTER TABLE hrd_absensi DROP INDEX idx_hrd_absensi_unit_tanggal_id,
    ALGORITHM = INPLACE, LOCK = NONE;
