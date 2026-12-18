-- Menghapus HRD_FINGER.IDDATA dari tools/iddata/oracle.sql. Hentikan Agent dan pasang
-- kembali versi yang tidak memakai IDDATA DULU: versi baru gagal tanpa kolom ini.
-- Nilai unit pada tap yang sudah ditulis ikut hilang; tapnya sendiri tidak dihapus.
WHENEVER SQLERROR EXIT FAILURE
ALTER SESSION SET DDL_LOCK_TIMEOUT = 10;
ALTER TABLE HRD_FINGER DROP COLUMN IDDATA;
