# Bandingkan ekspor hanya-baca Woowtime, Oracle dan MySQL sebelum aktivasi live.
# $Dir berisi woowtime.csv, karyawan.csv, finger.csv, rekap.csv dan mysql.csv dari tools/reconcile/*.sql.
# Hasil rinci ke $Dir\hasil.csv (memuat data pribadi, simpan di folder terlindungi).
# Exit 1 bila ada kategori yang harus ditinjau sebelum aktivasi.
param([Parameter(Mandatory)][string]$Dir, [string]$Site = 'KANPUS')
$ErrorActionPreference = 'Stop'
# sqlplus SPOOL starts the file with an empty line, which Import-Csv would take as the header.
function Read-Export([string]$Name) {
    @(Get-Content -LiteralPath (Join-Path $Dir $Name) -Encoding utf8 | Where-Object { $_ -ne '' } | ConvertFrom-Csv)
}
function New-Map { [hashtable]::new([StringComparer]::Ordinal) }
$results = [Collections.Generic.List[object]]::new()
function Add-Result($Category, $Day, $Id, $Detail) {
    $results.Add([pscustomobject]@{ Kategori = $Category; Tanggal = $Day; ID = $Id; Detail = $Detail })
}

# Kepemilikan unit mengikuti db::verify_owners: ABSENID semua unit, NOABSEN hanya unit lain.
$units = New-Map
foreach ($k in Read-Export 'karyawan.csv') {
    if ($k.KOLOM -eq 'NOABSEN' -and $k.IDDATA -eq $Site) { continue }
    if (!$units.ContainsKey($k.ID)) { $units[$k.ID] = [Collections.Generic.HashSet[string]]::new() }
    [void]$units[$k.ID].Add($k.IDDATA)
}
function Get-OwnerIssue([string]$Id) {
    $u = $units[$Id]
    if (!$u) { 'TIDAK_TERDAFTAR' } elseif (!$u.Contains($Site)) { 'BUKAN_KANPUS' } elseif ($u.Count -gt 1) { 'KONFLIK_UNIT' }
}

$finger = New-Map
foreach ($f in Read-Export 'finger.csv') { $finger["$($f.IDKARYAWAN)|$($f.ABSENSI)"] += 1 }

$woowtime = Read-Export 'woowtime.csv'
Write-Host 'Catatan Woowtime per tanggal:'
$woowtime | Group-Object { $_.checktime.Substring(0, 10) } | Sort-Object Name | Format-Table Name, Count -AutoSize | Out-Host

# Agent menyimpan satu tap per ID dan detik.
$source = New-Map
foreach ($w in $woowtime) {
    $key = "$($w.userid)|$($w.checktime)"
    if ($source.ContainsKey($key)) { continue }
    $source[$key] = $true
    $category = Get-OwnerIssue $w.userid
    if (!$category) {
        $category = switch ($finger[$key]) { $null { 'BELUM_MASUK' } 1 { 'SESUAI' } default { 'DUPLIKAT_ORACLE' } }
    }
    Add-Result $category $w.checktime.Substring(0, 10) $w.userid $w.checktime
}
foreach ($key in $finger.Keys) {
    $id, $time = $key.Split('|', 2)
    if (!$source.ContainsKey($key) -and !(Get-OwnerIssue $id)) { Add-Result 'HANYA_ORACLE' $time.Substring(0, 10) $id $time }
}

# Rekap: 13 kolom dibandingkan persis seperti worker sebelum DML.
$oracleColumns = 'IDKARYAWAN', 'NAMA', 'TANGGAL', 'NAMA_HARI', 'NAMABULAN', 'INFOLIBUR', 'INFOLIBUR2', 'JAM_MASUK',
    'JAM_TERLAMBAT', 'JAM_ISTIRAHAT', 'JAM_KEMBALI_ISTIRAHAT', 'TL_KEMBALI', 'JAM_PULANG'
$mysqlColumns = 'ABSENID', 'NAMA', 'TANGGAL', 'NAMAHARI', 'NAMABULAN', 'INFOLIBUR', 'INFOLIBUR2', 'JAMMASUK',
    'JAMTERLAMBAT', 'JAMISTIRAHAT', 'JAMKEMBALIISTIRAHAT', 'TERLAMBATISTIRAHAT', 'JAMPULANG'
$mysql = New-Map
foreach ($m in Read-Export 'mysql.csv') {
    $key = "$($m.ABSENID)|$($m.TANGGAL)"
    if (!$mysql.ContainsKey($key)) { $mysql[$key] = [Collections.Generic.List[object]]::new() }
    $mysql[$key].Add($m)
}
$seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
$rekap = Read-Export 'rekap.csv'
# Rekap bulanan juga menulis hari tanpa JAM_MASUK ke MySQL, jadi baris itu bukan HANYA_MYSQL.
foreach ($o in $rekap) { [void]$seen.Add("$($o.IDKARYAWAN)|$($o.TANGGAL)") }
# Rekap harian hanya memuat baris dengan JAM_MASUK.
foreach ($o in $rekap | Where-Object JAM_MASUK) {
    $key = "$($o.IDKARYAWAN)|$($o.TANGGAL)"
    $rows = $mysql[$key]
    if (!$rows) { Add-Result 'REKAP_BELUM' $o.TANGGAL $o.IDKARYAWAN ''; continue }
    if ($rows.Count -gt 1) { Add-Result 'REKAP_DUPLIKAT' $o.TANGGAL $o.IDKARYAWAN $rows.Count; continue }
    $diff = 0..12 | Where-Object { [string]$o.($oracleColumns[$_]) -cne [string]$rows[0].($mysqlColumns[$_]) } |
        ForEach-Object { $mysqlColumns[$_] }
    Add-Result ($diff ? 'REKAP_BERBEDA' : 'REKAP_SESUAI') $o.TANGGAL $o.IDKARYAWAN ($diff -join ',')
}
foreach ($key in $mysql.Keys) {
    if ($seen.Contains($key)) { continue }
    $id, $day = $key.Split('|', 2)
    Add-Result ($mysql[$key].Count -gt 1 ? 'REKAP_DUPLIKAT' : 'HANYA_MYSQL') $day $id ''
}

$results | Export-Csv -LiteralPath (Join-Path $Dir 'hasil.csv') -NoTypeInformation -Encoding utf8
$results | Group-Object Kategori | Sort-Object Name | Format-Table Name, Count -AutoSize | Out-Host
# BELUM_MASUK dan REKAP_BELUM diantrekan ulang oleh rekonsiliasi worker untuk hari ini dan kemarin.
$review = $results | Where-Object Kategori -notin 'SESUAI', 'BELUM_MASUK', 'REKAP_SESUAI', 'REKAP_BELUM'
if ($review) {
    Write-Host "TUNDA AKTIVASI: $(@($review).Count) baris perlu ditinjau. Lihat hasil.csv."
    exit 1
}
Write-Host 'Tidak ada perbedaan yang perlu ditinjau.'
