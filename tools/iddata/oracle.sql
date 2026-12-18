-- Menambah HRD_FINGER.IDDATA agar tap tiap unit terpisah walau ID absen sama di unit lain.
-- Jalankan sebagai pemilik HRD_FINGER setelah persetujuan DBA, SEBELUM memasang Agent
-- versi yang menulis IDDATA. Kolom boleh NULL dan tanpa default, jadi ADD hanya mengubah
-- metadata: tidak ada baris yang diubah. Baris lama serta izin/cuti dari aplikasi HRD
-- tetap NULL dan dihitung oleh rekap semua unit, seperti sebelumnya.
WHENEVER SQLERROR EXIT FAILURE ROLLBACK
SET PAGESIZE 100 LINESIZE 200 FEEDBACK ON

PROMPT === 1. Pemeriksaan awal (read-only)
SELECT USER AS schema_user FROM dual;
SELECT column_name, data_type, data_length FROM user_tab_columns
WHERE table_name = 'HRD_KARYAWAN' AND column_name = 'IDDATA';
BEGIN
    FOR r IN (SELECT 1 FROM user_tables WHERE table_name = 'HRD_FINGER' HAVING COUNT(*) = 0) LOOP
        RAISE_APPLICATION_ERROR(-20001, 'HRD_FINGER bukan milik user ini');
    END LOOP;
    FOR r IN (SELECT 1 FROM user_tab_columns
              WHERE table_name = 'HRD_FINGER' AND column_name = 'IDDATA') LOOP
        RAISE_APPLICATION_ERROR(-20002, 'HRD_FINGER.IDDATA sudah ada');
    END LOOP;
    FOR r IN (SELECT 1 FROM HRD_KARYAWAN WHERE LENGTH(TRIM(IDDATA)) > 20 AND ROWNUM = 1) LOOP
        RAISE_APPLICATION_ERROR(-20003, 'Ada HRD_KARYAWAN.IDDATA lebih dari 20 karakter');
    END LOOP;
END;
/

PROMPT === 2. Tambah kolom
-- Gagal cepat daripada antre di belakang transaksi panjang pada HRD_FINGER.
ALTER SESSION SET DDL_LOCK_TIMEOUT = 10;
ALTER TABLE HRD_FINGER ADD (IDDATA VARCHAR2(20));

PROMPT === 3. Verifikasi
SELECT column_name, data_type, data_length, nullable FROM user_tab_columns
WHERE table_name = 'HRD_FINGER' AND column_name = 'IDDATA';

PROMPT === 4. Info: ID yang dipakai lebih dari satu unit (read-only)
-- Tap lama ID ini (IDDATA NULL) tetap terhitung di rekap setiap unit pemiliknya.
-- Isi IDDATA baris lama tersebut secara manual (misalnya per IDMESIN) bila perlu dipisah.
SELECT id, COUNT(DISTINCT unit) AS units, LISTAGG(unit, ',') WITHIN GROUP (ORDER BY unit) AS unit_list
FROM (
    SELECT DISTINCT TRIM(ABSENID) AS id, TRIM(IDDATA) AS unit FROM HRD_KARYAWAN
    WHERE ABSENID IS NOT NULL AND TRIM(IDDATA) IN ('KANPUS', 'FBNPAHLAWAN')
    UNION
    SELECT DISTINCT TRIM(NOABSEN), TRIM(IDDATA) FROM HRD_KARYAWAN
    WHERE NOABSEN IS NOT NULL AND TRIM(IDDATA) NOT IN ('KANPUS', 'FBNPAHLAWAN')
)
GROUP BY id HAVING COUNT(DISTINCT unit) > 1 ORDER BY id;
