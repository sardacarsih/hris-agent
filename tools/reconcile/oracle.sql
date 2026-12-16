-- Read-only. Ekspor setiap SELECT ke CSV dengan header sesuai alias.
-- :hari = tanggal aktivasi, format YYYY-MM-DD.

-- karyawan.csv. Hapus bagian UNION ALL bila HRD_KARYAWAN tidak memiliki NOABSEN.
SELECT TRIM(CAST(ABSENID AS VARCHAR2(128))) AS ID, TRIM(IDDATA) AS IDDATA, 'ABSENID' AS KOLOM
FROM HRD_KARYAWAN WHERE ABSENID IS NOT NULL
UNION ALL
SELECT TRIM(CAST(NOABSEN AS VARCHAR2(128))), TRIM(IDDATA), 'NOABSEN'
FROM HRD_KARYAWAN WHERE NOABSEN IS NOT NULL;

-- finger.csv. Baris izin dan cuti bukan tap mesin.
SELECT TRIM(IDKARYAWAN) AS IDKARYAWAN, TO_CHAR(ABSENSI, 'YYYY-MM-DD HH24:MI:SS') AS ABSENSI
FROM HRD_FINGER
WHERE ABSENSI >= TO_DATE(:hari, 'YYYY-MM-DD') - 1 AND ABSENSI < TO_DATE(:hari, 'YYYY-MM-DD') + 1
  AND NO_IZIN IS NULL AND NO_CUTI IS NULL;

-- rekap.csv: jalankan sql/office.sql apa adanya dengan
-- :tglawal = sehari sebelum aktivasi (DD-MM-YYYY), :tglakhir = hari aktivasi (DD-MM-YYYY), :site = 'KANPUS'.
