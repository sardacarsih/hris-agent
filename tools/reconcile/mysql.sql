-- Read-only. Ekspor ke mysql.csv dengan header sesuai alias.
-- Isi kedua tanggal: sehari sebelum aktivasi dan hari aktivasi.
-- Client MySQL 8 memakai utf8mb4_0900_ai_ci; hrd_absensi memakai utf8mb4_unicode_ci.
SET NAMES utf8mb4 COLLATE utf8mb4_unicode_ci;
SET @d1 = '15-12-2026', @d2 = '16-12-2026';
SELECT ABSENID, NAMA,
       IF(TANGGAL REGEXP '^[0-9]{4}-', DATE_FORMAT(TANGGAL, '%d-%m-%Y'), TANGGAL) AS TANGGAL,
       NAMAHARI, NAMABULAN, INFOLIBUR, INFOLIBUR2, JAMMASUK, JAMTERLAMBAT,
       JAMISTIRAHAT, JAMKEMBALIISTIRAHAT, TERLAMBATISTIRAHAT, JAMPULANG
FROM hrd_absensi
WHERE IDDATA = 'KANPUS'
  AND IF(TANGGAL REGEXP '^[0-9]{4}-', DATE_FORMAT(TANGGAL, '%d-%m-%Y'), TANGGAL) IN (@d1, @d2);
