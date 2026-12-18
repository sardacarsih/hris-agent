WITH DateRange AS (
    SELECT TO_DATE(:tglawal,'DD-MM-YYYY') AS StartDate,
           TO_DATE(:tglakhir,'DD-MM-YYYY') AS EndDate FROM dual
),
DateNumbers AS (
    SELECT StartDate + LEVEL - 1 AS Tanggal FROM DateRange
    CONNECT BY LEVEL <= EndDate - StartDate + 1
),
Employees AS (
    SELECT DISTINCT B.ABSENID, B.NAMA
    FROM HRD_KARYAWAN B
    WHERE B.NONAKTIF = 'T' AND B.IDDATA = :site /*employee_scope*/
),
Attendance AS (
    SELECT A.IDKARYAWAN, TRUNC(A.ABSENSI) AS Tanggal,
           CASE WHEN A.NO_IZIN IS NULL AND A.NO_CUTI IS NULL
                THEN TO_CHAR(A.ABSENSI, 'HH24:MI:SS') END AS ClockTime,
           CASE WHEN A.NO_IZIN LIKE '%P1' OR A.NO_IZIN LIKE '%P2' THEN 'IZIN'
                WHEN A.NO_IZIN LIKE '%S' THEN 'SAKIT'
                WHEN A.NO_IZIN LIKE '%C' THEN 'CUTI'
                WHEN A.NO_IZIN LIKE '%CM' THEN 'CUTI MELAHIRKAN'
                WHEN A.NO_IZIN LIKE '%D' THEN 'DINAS'
                WHEN A.NO_IZIN LIKE '%M' THEN 'MANGKIR'
                WHEN A.NO_IZIN LIKE '%MK' THEN 'MASUK KERJA'
                WHEN A.NO_IZIN IS NOT NULL THEN 'IZIN'
                WHEN A.NO_CUTI IS NOT NULL THEN 'CUTI' END AS LeaveInfo
    FROM HRD_FINGER A CROSS JOIN DateRange R
    WHERE A.ABSENSI >= R.StartDate AND A.ABSENSI < R.EndDate + 1
      AND NVL(A.IDDATA, :site) = :site
      AND EXISTS (SELECT 1 FROM Employees E WHERE E.ABSENID = A.IDKARYAWAN)
),
Punches AS (
    SELECT IDKARYAWAN, Tanggal, MAX(LeaveInfo) AS LeaveInfo,
           MIN(ClockTime) AS JAM_MASUK,
           MIN(CASE WHEN ClockTime > '07:31:00' AND ClockTime <= '09:30:00'
                    THEN ClockTime END) AS JAM_TERLAMBAT,
           MIN(CASE WHEN ClockTime BETWEEN
                    CASE WHEN Tanggal - TRUNC(Tanggal,'IW') = 4 THEN '11:15:00' ELSE '11:30:00' END
                    AND '12:30:00' THEN ClockTime END) AS JAM_ISTIRAHAT,
           MIN(CASE WHEN ClockTime BETWEEN '12:30:00' AND '15:00:00'
                    THEN ClockTime END) AS JAM_KEMBALI_ISTIRAHAT,
           MIN(CASE WHEN ClockTime BETWEEN '13:00:00' AND '15:00:00'
                    THEN ClockTime END) AS TL_KEMBALI,
           MAX(CASE WHEN Tanggal - TRUNC(Tanggal,'IW') = 5 OR ClockTime >= '16:30:00'
                    THEN ClockTime END) AS JAM_PULANG
    FROM Attendance GROUP BY IDKARYAWAN, Tanggal
),
Holidays AS (
    SELECT DN.Tanggal, MAX(LI.INFOLIBUR) AS Info
    FROM DateNumbers DN JOIN HRD_LIBURNASIONAL LI
      ON LI.TGLLIBUR >= DN.Tanggal AND LI.TGLLIBUR < DN.Tanggal + 1 /*holiday_unit*/
    GROUP BY DN.Tanggal
),
Permissions AS (
    SELECT DN.Tanggal, IZ.NOABSEN, MAX(IZ.KETERANGAN) AS Info
    FROM DateNumbers DN JOIN HRD_IZIN IZ
      ON IZ.DARI >= DN.Tanggal AND IZ.DARI < DN.Tanggal + 1 /*permission_unit*/
    WHERE EXISTS (SELECT 1 FROM Employees E WHERE E.ABSENID = IZ.NOABSEN)
    GROUP BY DN.Tanggal, IZ.NOABSEN
)
SELECT B.ABSENID || '-' || :site AS IDKARYAWAN, B.NAMA,
       TO_CHAR(DN.Tanggal, 'DD-MM-YYYY') AS TANGGAL,
       TO_CHAR(DN.Tanggal, 'DAY', 'NLS_DATE_LANGUAGE=INDONESIAN') AS NAMA_HARI,
       TO_CHAR(DN.Tanggal, 'MONTH', 'NLS_DATE_LANGUAGE=INDONESIAN') AS NAMABULAN,
       CASE WHEN P.LeaveInfo IS NULL THEN H.Info
            WHEN P.JAM_MASUK IS NULL OR H.Info IS NULL THEN P.LeaveInfo
            ELSE GREATEST(P.LeaveInfo,H.Info) END AS INFOLIBUR,
       I.Info AS INFOLIBUR2, P.JAM_MASUK, P.JAM_TERLAMBAT, P.JAM_ISTIRAHAT,
       P.JAM_KEMBALI_ISTIRAHAT, P.TL_KEMBALI, P.JAM_PULANG
FROM DateNumbers DN CROSS JOIN Employees B
LEFT JOIN Punches P ON P.IDKARYAWAN = B.ABSENID AND P.Tanggal = DN.Tanggal
LEFT JOIN Holidays H ON H.Tanggal = DN.Tanggal
LEFT JOIN Permissions I ON I.NOABSEN = B.ABSENID AND I.Tanggal = DN.Tanggal
WHERE DN.Tanggal - TRUNC(DN.Tanggal,'IW') <> 6 /*daily_filter*/
ORDER BY DN.Tanggal, B.ABSENID
