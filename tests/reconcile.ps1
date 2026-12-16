# Self-check for tools/reconcile/compare.ps1 with synthetic exports.
$ErrorActionPreference = 'Stop'
$dir = Join-Path ([IO.Path]::GetTempPath()) ([IO.Path]::GetRandomFileName())
New-Item -ItemType Directory -Path $dir | Out-Null
try {
    Set-Content -LiteralPath "$dir\karyawan.csv" -Value @(
        'ID,IDDATA,KOLOM', '1,KANPUS,ABSENID', '2,KANPUS,ABSENID', '3,KANPUS,ABSENID', '3,KSKPKS,NOABSEN',
        '4,KSKPKS,ABSENID', '5,KANPUS,ABSENID', '6,KANPUS,ABSENID', '6,KANPUS,NOABSEN', 'a7,KANPUS,ABSENID')
    Set-Content -LiteralPath "$dir\woowtime.csv" -Value @(
        'userid,checktime', '1,2026-12-15 07:00:00', '1,2026-12-15 07:00:00', '2,2026-12-16 07:10:00',
        '3,2026-12-16 07:20:00', '4,2026-12-16 07:30:00', '9,2026-12-16 07:40:00', '5,2026-12-16 07:50:00',
        '6,2026-12-16 08:00:00', 'A7,2026-12-16 08:10:00')
    Set-Content -LiteralPath "$dir\finger.csv" -Value @(
        'IDKARYAWAN,ABSENSI', '1,2026-12-15 07:00:00', '5,2026-12-16 07:50:00', '5,2026-12-16 07:50:00',
        '6,2026-12-16 08:00:00', '2,2026-12-16 12:00:00', '4,2026-12-16 09:00:00')
    Set-Content -LiteralPath "$dir\rekap.csv" -Value @(
        '', 'IDKARYAWAN,NAMA,TANGGAL,NAMA_HARI,NAMABULAN,INFOLIBUR,INFOLIBUR2,JAM_MASUK,JAM_TERLAMBAT,JAM_ISTIRAHAT,JAM_KEMBALI_ISTIRAHAT,TL_KEMBALI,JAM_PULANG',
        '1-KANPUS,A,15-12-2026,SELASA,DESEMBER,,,07:00:00,,,,,',
        '5-KANPUS,E,16-12-2026,RABU,DESEMBER,,,07:50:00,,,,,',
        '6-KANPUS,F,16-12-2026,RABU,DESEMBER,,,08:00:00,,,,,',
        '2-KANPUS,B,16-12-2026,RABU,DESEMBER,,,12:00:00,,,,,',
        '8-KANPUS,H,16-12-2026,RABU,DESEMBER,,,,,,,,')
    Set-Content -LiteralPath "$dir\mysql.csv" -Value @(
        'ABSENID,NAMA,TANGGAL,NAMAHARI,NAMABULAN,INFOLIBUR,INFOLIBUR2,JAMMASUK,JAMTERLAMBAT,JAMISTIRAHAT,JAMKEMBALIISTIRAHAT,TERLAMBATISTIRAHAT,JAMPULANG',
        '1-KANPUS,A,15-12-2026,SELASA,DESEMBER,,,07:00:00,,,,,',
        '5-KANPUS,E,16-12-2026,RABU,DESEMBER,,,07:51:00,,,,,',
        '6-KANPUS,F,16-12-2026,RABU,DESEMBER,,,08:00:00,,,,,', '6-KANPUS,F,16-12-2026,RABU,DESEMBER,,,08:00:00,,,,,',
        '9-KANPUS,X,16-12-2026,RABU,DESEMBER,,,,,,,,', '8-KANPUS,H,16-12-2026,RABU,DESEMBER,,,,,,,,')

    $output = pwsh -NoProfile -File (Join-Path $PSScriptRoot '..\tools\reconcile\compare.ps1') -Dir $dir
    if ($LASTEXITCODE -ne 1) { throw "Expected exit 1, got $LASTEXITCODE`n$output" }
    $actual = Import-Csv -LiteralPath "$dir\hasil.csv" | ForEach-Object { "$($_.Kategori) $($_.ID) $($_.Detail)" } | Sort-Object
    $expected = @(
        'BELUM_MASUK 2 2026-12-16 07:10:00', 'BUKAN_KANPUS 4 2026-12-16 07:30:00',
        'DUPLIKAT_ORACLE 5 2026-12-16 07:50:00', 'HANYA_MYSQL 9-KANPUS ', 'HANYA_ORACLE 2 2026-12-16 12:00:00',
        'KONFLIK_UNIT 3 2026-12-16 07:20:00', 'REKAP_BELUM 2-KANPUS ', 'REKAP_BERBEDA 5-KANPUS JAMMASUK',
        'REKAP_DUPLIKAT 6-KANPUS 2', 'REKAP_SESUAI 1-KANPUS ', 'SESUAI 1 2026-12-15 07:00:00',
        'SESUAI 6 2026-12-16 08:00:00', 'TIDAK_TERDAFTAR 9 2026-12-16 07:40:00', 'TIDAK_TERDAFTAR A7 2026-12-16 08:10:00'
    ) | Sort-Object
    $diff = Compare-Object $expected $actual -CaseSensitive
    if ($diff) { throw "Unexpected results:`n$($diff | Out-String)" }
    if (($output -join "`n") -notmatch '2026-12-15\s+2') { throw 'Raw per-day count missing' }
    Write-Host 'OK reconcile'
} finally {
    Remove-Item -LiteralPath $dir -Recurse -Force
}
