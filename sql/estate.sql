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
KaryawanNonSatpam AS (
    SELECT
        B.NOABSEN || '-' || :site AS IDKARYAWAN,
        B.NAMA,
        TO_CHAR(DN.Tanggal, 'DD-MM-YYYY') AS TANGGAL,
        TRIM(TO_CHAR(DN.Tanggal, 'DAY', 'NLS_DATE_LANGUAGE=INDONESIAN')) AS NAMA_HARI,
        TRIM(TO_CHAR(DN.Tanggal, 'MONTH', 'NLS_DATE_LANGUAGE=INDONESIAN')) AS NAMABULAN,
        CASE
            WHEN A.NO_IZIN LIKE '%P1' OR A.NO_IZIN LIKE '%P2' THEN 'IZIN'
            WHEN A.NO_IZIN LIKE '%S' THEN 'SAKIT'
            WHEN A.NO_IZIN LIKE '%C' THEN 'CUTI'
            WHEN A.NO_IZIN LIKE '%CM' THEN 'CUTI MELAHIRKAN'
            WHEN A.NO_IZIN LIKE '%D' THEN 'DINAS'
            WHEN A.NO_IZIN LIKE '%M' THEN 'MANGKIR'
            WHEN A.NO_IZIN IS NOT NULL THEN 'IZIN'
            WHEN A.NO_CUTI IS NOT NULL THEN 'CUTI'
            WHEN A.NO_BA IS NOT NULL THEN 'BA'
            WHEN LI.INFOLIBUR IS NULL THEN
                CASE WHEN DN.Tanggal - TRUNC(DN.Tanggal, 'IW') = 6 THEN 'LIBUR'
                     ELSE NULL
                END
            ELSE LI.INFOLIBUR
        END AS INFOLIBUR,
        NULL AS INFOLIBUR2,
        MIN(
            CASE
                WHEN A.NO_IZIN IS NOT NULL THEN NULL
                WHEN A.NO_CUTI IS NOT NULL THEN NULL
                WHEN B.STATUS_ABSENSI = 2 THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS')
                ELSE
                    CASE
                        WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') BETWEEN '05:00:00' AND '07:00:59' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS')
                        ELSE NULL
                    END
            END
        ) AS JAM_MASUK,
        MIN(CASE
            WHEN A.NO_IZIN IS NOT NULL THEN NULL
            WHEN A.NO_CUTI IS NOT NULL THEN NULL
            WHEN A.NO_BA IS NOT NULL THEN NULL
            ELSE
                CASE WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') >= '07:01:00' AND TO_CHAR(A.ABSENSI, 'HH24:MI:SS') <= '09:30:00' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') END
        END) AS JAM_TERLAMBAT,
        MIN(CASE
            WHEN B.STATUS_ABSENSI2 IS NOT NULL AND TO_CHAR(DN.Tanggal, 'DY', 'NLS_DATE_LANGUAGE=ENGLISH') = 'FRI' THEN
                CASE
                    WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') >= '11:00:00' AND TO_CHAR(A.ABSENSI, 'HH24:MI:SS') <= '12:30:00' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS')
                    ELSE NULL
                END
            WHEN B.STATUS_ABSENSI = 2 THEN NULL
            WHEN A.NO_IZIN IS NOT NULL THEN NULL
            WHEN A.NO_CUTI IS NOT NULL THEN NULL
            WHEN A.NO_BA IS NOT NULL THEN NULL
            ELSE
                CASE
                    WHEN TO_CHAR(DN.Tanggal, 'DY', 'NLS_DATE_LANGUAGE=ENGLISH') = 'FRI' THEN
                        CASE WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') >= '10:59:59' AND TO_CHAR(A.ABSENSI, 'HH24:MI:SS') <= '12:30:00' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') END
                    ELSE
                        CASE WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') >= '10:59:59' AND TO_CHAR(A.ABSENSI, 'HH24:MI:SS') <= '12:30:00' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') END
                END
        END) AS JAM_ISTIRAHAT,
        MIN(CASE
            WHEN B.STATUS_ABSENSI2 IS NOT NULL AND TO_CHAR(DN.Tanggal, 'DY', 'NLS_DATE_LANGUAGE=ENGLISH') = 'FRI' THEN
                CASE
                    WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') >= '13:00:00' AND TO_CHAR(A.ABSENSI, 'HH24:MI:SS') <= '16:00:00' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS')
                    ELSE NULL
                END
            WHEN B.STATUS_ABSENSI = 2 THEN NULL
            WHEN A.NO_IZIN IS NOT NULL THEN NULL
            WHEN A.NO_CUTI IS NOT NULL THEN NULL
            WHEN A.NO_BA IS NOT NULL THEN NULL
            ELSE
                CASE
                    WHEN TO_CHAR(DN.Tanggal, 'DY', 'NLS_DATE_LANGUAGE=ENGLISH') = 'FRI' THEN
                        CASE WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') >= '12:00:00' AND TO_CHAR(A.ABSENSI, 'HH24:MI:SS') <= '16:00:00' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') END
                    ELSE
                        CASE WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') >= '12:00:00' AND TO_CHAR(A.ABSENSI, 'HH24:MI:SS') <= '16:00:00' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') END
                END
        END) AS JAM_KEMBALI_ISTIRAHAT,
        MIN(
            CASE
                WHEN A.NO_IZIN IS NOT NULL THEN NULL
                WHEN A.NO_CUTI IS NOT NULL THEN NULL
                WHEN A.NO_BA IS NOT NULL THEN NULL
                WHEN B.STATUS_ABSENSI = 2 THEN NULL
                ELSE
                    CASE
                        WHEN TO_CHAR(DN.Tanggal, 'DY', 'NLS_DATE_LANGUAGE=ENGLISH') = 'FRI' THEN
                            CASE
                                WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') BETWEEN '13:31:00' AND '15:00:00'
                                THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS')
                                ELSE NULL
                            END
                        ELSE
                            CASE
                                WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') BETWEEN '13:31:00' AND '15:00:00'
                                THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS')
                                ELSE NULL
                            END
                    END
            END
        ) AS TL_KEMBALI,
        MAX(
            CASE
                WHEN A.NO_IZIN IS NOT NULL OR A.NO_CUTI IS NOT NULL OR A.NO_BA IS NOT NULL THEN NULL
                WHEN B.STATUS_ABSENSI = 2 THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS')
                WHEN B.STATUS_ABSENSI2 IS NOT NULL
                    AND TO_CHAR(DN.Tanggal, 'DY', 'NLS_DATE_LANGUAGE=ENGLISH') = 'FRI'
                    AND TO_CHAR(A.ABSENSI, 'HH24:MI:SS') >= '13:00:00' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS')
                WHEN TO_CHAR(DN.Tanggal, 'DY', 'NLS_DATE_LANGUAGE=ENGLISH') = 'SAT' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS')
                WHEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') >= '15:30:00' THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS')
                ELSE NULL
            END
        ) AS JAM_PULANG
    FROM DateNumbers DN
    CROSS JOIN HRD_KARYAWAN B
    LEFT JOIN HRD_FINGER A ON TRUNC(A.ABSENSI) = DN.Tanggal AND A.IDKARYAWAN = B.NOABSEN
        AND NVL(A.IDDATA, :site) = :site
    LEFT JOIN HRD_LIBURNASIONAL LI ON TRUNC(LI.TGLLIBUR) = DN.Tanggal AND LI.IDDATA = :site
    WHERE
        DN.Tanggal - TRUNC(DN.Tanggal, 'IW') <> 6
        AND B.AKTIF = 'Y'
        AND B.IDDATA = :site
        AND (A.STATUS IS NULL OR A.STATUS != 'SATPAM')
        AND B.STATUS_KARYAWAN = '1'
    GROUP BY
        B.NOABSEN, B.NAMA, DN.Tanggal,
        CASE
            WHEN A.NO_IZIN LIKE '%P1' OR A.NO_IZIN LIKE '%P2' THEN 'IZIN'
            WHEN A.NO_IZIN LIKE '%S' THEN 'SAKIT'
            WHEN A.NO_IZIN LIKE '%C' THEN 'CUTI'
            WHEN A.NO_IZIN LIKE '%CM' THEN 'CUTI MELAHIRKAN'
            WHEN A.NO_IZIN LIKE '%D' THEN 'DINAS'
            WHEN A.NO_IZIN LIKE '%M' THEN 'MANGKIR'
            WHEN A.NO_IZIN IS NOT NULL THEN 'IZIN'
            WHEN A.NO_CUTI IS NOT NULL THEN 'CUTI'
            WHEN A.NO_BA IS NOT NULL THEN 'BA'
            WHEN LI.INFOLIBUR IS NULL THEN
                CASE WHEN DN.Tanggal - TRUNC(DN.Tanggal, 'IW') = 6 THEN 'LIBUR'
                     ELSE NULL
                END
            ELSE LI.INFOLIBUR
        END,
        TO_CHAR(DN.Tanggal, 'DAY', 'NLS_DATE_LANGUAGE=INDONESIAN'),
        TO_CHAR(DN.Tanggal, 'MONTH', 'NLS_DATE_LANGUAGE=INDONESIAN')
),
JadwalSatpam AS (
    SELECT
        J.NIK,
        K.NOABSEN,
        K.NAMA,
        TO_DATE(J.PERIODE || J.TGL, 'YYYYMMDD') AS TANGGAL,
        J.PERIODE,
        J.IDDATA,
        J.SHIFT
    FROM (
        SELECT
            NIK, PERIODE, IDDATA, SHIFT, COL AS TGL
        FROM HRD_JADWAL_SATPAM
        UNPIVOT (
            SHIFT FOR COL IN (
                TGL01 AS '01', TGL02 AS '02', TGL03 AS '03', TGL04 AS '04', TGL05 AS '05',
                TGL06 AS '06', TGL07 AS '07', TGL08 AS '08', TGL09 AS '09', TGL10 AS '10',
                TGL11 AS '11', TGL12 AS '12', TGL13 AS '13', TGL14 AS '14', TGL15 AS '15',
                TGL16 AS '16', TGL17 AS '17', TGL18 AS '18', TGL19 AS '19', TGL20 AS '20',
                TGL21 AS '21', TGL22 AS '22', TGL23 AS '23', TGL24 AS '24', TGL25 AS '25',
                TGL26 AS '26', TGL27 AS '27', TGL28 AS '28', TGL29 AS '29', TGL30 AS '30',
                TGL31 AS '31'
            )
        )
    ) J
    JOIN HRD_KARYAWAN K ON K.NIK = J.NIK AND K.IDDATA = J.IDDATA
    WHERE J.PERIODE = :periode AND J.IDDATA = :site
),
Satpam AS (
    SELECT
        NOABSEN || '-' || :site AS IDKARYAWAN,
        NAMA,
        TO_CHAR(TANGGAL, 'DD-MM-YYYY') AS TANGGAL,
        CASE MOD(TANGGAL - TRUNC(TANGGAL, 'IW') + 1, 7) + 1
            WHEN 1 THEN 'MINGGU'
            WHEN 2 THEN 'SENIN'
            WHEN 3 THEN 'SELASA'
            WHEN 4 THEN 'RABU'
            WHEN 5 THEN 'KAMIS'
            WHEN 6 THEN 'JUMAT'
            WHEN 7 THEN 'SABTU'
        END AS NAMA_HARI,
        CASE EXTRACT(MONTH FROM TANGGAL)
            WHEN 1 THEN 'JANUARI'
            WHEN 2 THEN 'FEBRUARI'
            WHEN 3 THEN 'MARET'
            WHEN 4 THEN 'APRIL'
            WHEN 5 THEN 'MEI'
            WHEN 6 THEN 'JUNI'
            WHEN 7 THEN 'JULI'
            WHEN 8 THEN 'AGUSTUS'
            WHEN 9 THEN 'SEPTEMBER'
            WHEN 10 THEN 'OKTOBER'
            WHEN 11 THEN 'NOVEMBER'
            WHEN 12 THEN 'DESEMBER'
        END AS NAMABULAN,
        CASE
            WHEN F_NO_IZIN IS NULL THEN NULL
            WHEN F_NO_IZIN LIKE '%CM%' THEN 'CM'
            WHEN F_NO_IZIN LIKE '%P2%' THEN 'P2'
            WHEN F_NO_IZIN LIKE '%P1%' THEN 'P1'
            WHEN F_NO_IZIN LIKE '%S%'  THEN 'S'
            WHEN F_NO_IZIN LIKE '%C%'  THEN 'C'
            WHEN F_NO_IZIN LIKE '%D%'  THEN 'D'
            WHEN F_NO_IZIN LIKE '%M%'  THEN 'M'
            ELSE 'IZIN'
        END AS INFOLIBUR,
        NULL AS INFOLIBUR2,
        JAM_MASUK,
        NULL AS JAM_TERLAMBAT,
        NULL AS JAM_ISTIRAHAT,
        NULL AS JAM_KEMBALI_ISTIRAHAT,
        NULL AS TL_KEMBALI,
        JAM_PULANG
    FROM (
        SELECT
            J.NIK,
            J.NOABSEN,
            J.NAMA,
            J.TANGGAL,
            J.SHIFT,
            TO_CHAR(
                MIN(CASE
                    WHEN J.SHIFT = 'PAGI' AND TO_CHAR(F.ABSENSI, 'HH24:MI:SS') BETWEEN '05:00:00' AND '08:00:00' AND TRUNC(F.ABSENSI) = J.TANGGAL THEN F.ABSENSI
                    WHEN J.SHIFT = 'SIANG' AND TO_CHAR(F.ABSENSI, 'HH24:MI:SS') BETWEEN '13:00:00' AND '15:00:00' AND TRUNC(F.ABSENSI) = J.TANGGAL THEN F.ABSENSI
                    WHEN J.SHIFT = 'MALAM' AND TO_CHAR(F.ABSENSI, 'HH24:MI:SS') BETWEEN '21:00:00' AND '23:59:59' AND TRUNC(F.ABSENSI) = J.TANGGAL THEN F.ABSENSI
                END), 'HH24:MI'
            ) AS JAM_MASUK,
            TO_CHAR(
                MAX(CASE
                    WHEN J.SHIFT = 'PAGI' AND TO_CHAR(F.ABSENSI, 'HH24:MI:SS') BETWEEN '14:00:00' AND '16:00:00' AND TRUNC(F.ABSENSI) = J.TANGGAL THEN F.ABSENSI
                    WHEN J.SHIFT = 'SIANG' AND TO_CHAR(F.ABSENSI, 'HH24:MI:SS') BETWEEN '22:00:00' AND '23:59:59' AND TRUNC(F.ABSENSI) = J.TANGGAL THEN F.ABSENSI
                    WHEN J.SHIFT = 'MALAM' AND TO_CHAR(F.ABSENSI, 'HH24:MI:SS') BETWEEN '06:00:00' AND '08:00:00' AND TRUNC(F.ABSENSI) = J.TANGGAL + 1 THEN F.ABSENSI
                END), 'HH24:MI'
            ) AS JAM_PULANG,
            MAX(CASE WHEN TRUNC(F.ABSENSI) = J.TANGGAL THEN F.NO_IZIN END) AS F_NO_IZIN
        FROM JadwalSatpam J
        LEFT JOIN HRD_FINGER F
            ON F.IDKARYAWAN = J.NOABSEN
            AND NVL(F.IDDATA, :site) = :site
            AND F.ABSENSI >= J.TANGGAL
            AND F.ABSENSI <= J.TANGGAL + 1 + INTERVAL '8' HOUR
            AND F.ABSENSI <= TO_DATE(J.PERIODE, 'YYYYMM') + INTERVAL '1' MONTH + INTERVAL '8' HOUR
        GROUP BY J.NIK, J.NOABSEN, J.NAMA, J.TANGGAL, J.SHIFT
    )
),
CombinedData AS (
    SELECT * FROM KaryawanNonSatpam
    UNION ALL
    SELECT * FROM Satpam
)
SELECT
    IDKARYAWAN,
    NAMA,
    TANGGAL,
    NAMA_HARI,
    NAMABULAN,
    INFOLIBUR,
    INFOLIBUR2,
    -- Logika: Jika JAM_MASUK NULL dan JAM_TERLAMBAT ada, gunakan JAM_TERLAMBAT
    CASE
        WHEN JAM_MASUK IS NULL AND JAM_TERLAMBAT IS NOT NULL THEN JAM_TERLAMBAT
        ELSE JAM_MASUK
    END AS JAM_MASUK,
    JAM_TERLAMBAT,
    JAM_ISTIRAHAT,
    -- Logika: Jika JAM_KEMBALI_ISTIRAHAT NULL dan TL_KEMBALI ada, gunakan TL_KEMBALI
    CASE
        WHEN JAM_KEMBALI_ISTIRAHAT IS NULL AND TL_KEMBALI IS NOT NULL THEN TL_KEMBALI
        ELSE JAM_KEMBALI_ISTIRAHAT
    END AS JAM_KEMBALI_ISTIRAHAT,
    TL_KEMBALI,
    JAM_PULANG
FROM CombinedData
ORDER BY TO_DATE(TANGGAL, 'DD-MM-YYYY'), IDKARYAWAN
