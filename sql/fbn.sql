WITH DateRange AS (
    SELECT TO_DATE(:tglawal,'DD-MM-YYYY') AS StartDate,
           TO_DATE(:tglakhir,'DD-MM-YYYY') AS EndDate
FROM dual
),
DateNumbers AS (
    SELECT StartDate + LEVEL - 1 AS Tanggal
    FROM DateRange
    CONNECT BY LEVEL <= EndDate - StartDate + 1
),
KaryawanPerBulan AS (
   SELECT
           B.ABSENID AS IDKARYAWAN,
           B.NAMA,
           TO_CHAR(DN.Tanggal, 'DD-MM-YYYY') AS TANGGAL,
           TO_CHAR(DN.Tanggal, 'DAY', 'NLS_DATE_LANGUAGE=INDONESIAN') AS NAMA_HARI,
           TO_CHAR(DN.Tanggal, 'MONTH', 'NLS_DATE_LANGUAGE=INDONESIAN') AS NAMABULAN,
           MAX(
               CASE
                   WHEN A.NO_IZIN LIKE '%P1' OR A.NO_IZIN LIKE '%P2' THEN 'IZIN'
                   WHEN A.NO_IZIN LIKE '%S' THEN 'SAKIT'
                   WHEN A.NO_IZIN LIKE '%C' THEN 'CUTI'
                   WHEN A.NO_IZIN LIKE '%CM' THEN 'CUTI MELAHIRKAN'
                   WHEN A.NO_IZIN LIKE '%D' THEN 'DINAS'
                   WHEN A.NO_IZIN LIKE '%M' THEN 'MANGKIR'
                   WHEN A.NO_IZIN LIKE '%MK' THEN 'MASUK KERJA'
                   WHEN A.NO_IZIN IS NOT NULL THEN 'IZIN'
                   WHEN A.NO_CUTI IS NOT NULL THEN 'CUTI'
                   WHEN LI.INFOLIBUR IS NULL THEN
                       CASE WHEN DN.Tanggal - TRUNC(DN.Tanggal, 'IW') = 6 THEN 'LIBUR'
                            ELSE NULL
                       END
                   ELSE LI.INFOLIBUR
               END
           ) AS INFOLIBUR,
           MAX(IZ.KETERANGAN) AS INFOLIBUR2, -- Menambahkan kolom INFOLIBUR2 dari HRD_IZIN
           MIN(
               CASE
                   WHEN A.NO_IZIN IS NOT NULL THEN NULL
                   WHEN A.NO_CUTI IS NOT NULL THEN NULL
                   ELSE TO_CHAR(A.ABSENSI, 'HH24:MI:SS')
               END
           ) AS JAM_MASUK,
           MIN(CASE
               WHEN A.NO_IZIN IS NOT NULL THEN NULL
               WHEN A.NO_CUTI IS NOT NULL THEN NULL
               ELSE
                   CASE WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') > '07:31:00' AND TO_CHAR(A.ABSENSI, 'HH24:MI:SS') <= '09:30:00' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') END
           END) AS JAM_TERLAMBAT,
           MIN(CASE
               WHEN A.NO_IZIN IS NOT NULL THEN NULL
               WHEN A.NO_CUTI IS NOT NULL THEN NULL
               ELSE
                   CASE
                       WHEN TO_CHAR(DN.Tanggal, 'DY', 'NLS_DATE_LANGUAGE=ENGLISH') = 'FRI' THEN
                           CASE WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') >= '11:15:00' AND TO_CHAR(A.ABSENSI, 'HH24:MI:SS') <= '12:30:00' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') END
                       ELSE
                           CASE WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') >= '11:30:00' AND TO_CHAR(A.ABSENSI, 'HH24:MI:SS') <= '12:30:00' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') END
                   END
           END) AS JAM_ISTIRAHAT,
           MIN(CASE
               WHEN A.NO_IZIN IS NOT NULL THEN NULL
               WHEN A.NO_CUTI IS NOT NULL THEN NULL
               ELSE
                   CASE
                       WHEN TO_CHAR(DN.Tanggal, 'DY', 'NLS_DATE_LANGUAGE=ENGLISH') = 'FRI' THEN
                           CASE WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') >= '12:30:00' AND TO_CHAR(A.ABSENSI, 'HH24:MI:SS') <= '15:00:00' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') END
                       ELSE
                           CASE WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') >= '12:30:00' AND TO_CHAR(A.ABSENSI, 'HH24:MI:SS') <= '15:00:00' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') END
                   END
           END) AS JAM_KEMBALI_ISTIRAHAT,
           MAX(
               CASE
                   WHEN A.NO_IZIN IS NOT NULL OR A.NO_CUTI IS NOT NULL THEN NULL
                   WHEN TO_CHAR(DN.Tanggal, 'DY', 'NLS_DATE_LANGUAGE=ENGLISH') = 'SAT' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS')
                   WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') >= '16:30:00' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS')
                   ELSE NULL
               END
           ) AS JAM_PULANG,
           MIN(CASE
               WHEN A.NO_IZIN IS NOT NULL THEN NULL
               WHEN A.NO_CUTI IS NOT NULL THEN NULL
               ELSE
                   CASE
                       WHEN TO_CHAR(DN.Tanggal, 'DY', 'NLS_DATE_LANGUAGE=ENGLISH') = 'FRI' THEN
                           CASE WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') >= '13:00:00' AND TO_CHAR(A.ABSENSI, 'HH24:MI:SS') <= '15:00:00' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') END
                       ELSE
                           CASE WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') >= '13:00:00' AND TO_CHAR(A.ABSENSI, 'HH24:MI:SS') <= '15:00:00' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') END
                   END
           END) AS TL_KEMBALI
    FROM
           DateNumbers DN
           CROSS JOIN HRD_KARYAWAN B
           LEFT JOIN HRD_FINGER A ON TRUNC(A.ABSENSI) = DN.Tanggal AND A.IDKARYAWAN = B.ABSENID
               AND NVL(A.IDDATA, :site) = :site
           LEFT JOIN HRD_LIBURNASIONAL LI ON TRUNC(LI.TGLLIBUR) = DN.Tanggal
           LEFT JOIN HRD_IZIN IZ ON TRUNC(IZ.DARI) = DN.Tanggal AND IZ.NOABSEN = B.ABSENID
    WHERE
           DN.Tanggal - TRUNC(DN.Tanggal, 'IW') <> 6
           AND B.NONAKTIF = 'T' AND B.IDDATA = :site
    GROUP BY
           B.ABSENID,
           B.NAMA,
           TO_CHAR(DN.Tanggal, 'DD-MM-YYYY'),
           TO_CHAR(DN.Tanggal, 'DAY', 'NLS_DATE_LANGUAGE=INDONESIAN'),
           TO_CHAR(DN.Tanggal, 'MONTH', 'NLS_DATE_LANGUAGE=INDONESIAN')
)
SELECT
       K.IDKARYAWAN || '-' || :site AS IDKARYAWAN,
       K.NAMA,
       K.TANGGAL,
       K.NAMA_HARI,
       K.NAMABULAN,
       K.INFOLIBUR,
       K.INFOLIBUR2,  -- Menambahkan INFOLIBUR2 di hasil akhir
       K.JAM_MASUK,
       K.JAM_TERLAMBAT,
       K.JAM_ISTIRAHAT,
       K.JAM_KEMBALI_ISTIRAHAT,
       K.TL_KEMBALI,
       K.JAM_PULANG
FROM
       KaryawanPerBulan K
ORDER BY
       TO_DATE(K.TANGGAL, 'DD-MM-YYYY')
