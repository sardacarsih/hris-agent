# Gabungkan kredensial DBA dari .env.pending ke .env tanpa menampilkan nilainya.
# Hanya lima kunci koneksi yang diterima. HRIS_LIVE tidak diubah.
param([string]$AgentDir = 'D:\HRISAgent')
$ErrorActionPreference = 'Stop'
$allowed = 'HRIS_POSTGRES', 'HRIS_ORACLE_DSN', 'HRIS_ORACLE_USER', 'HRIS_ORACLE_PASSWORD', 'HRIS_MYSQL'
$pendingPath = Join-Path $AgentDir '.env.pending'
$envPath = Join-Path $AgentDir '.env'

function Read-Pairs([string]$Path) {
    $pairs = [ordered]@{}
    foreach ($line in Get-Content -LiteralPath $Path) {
        if ($line -match '^\s*([A-Z0-9_]+)\s*=(.*)$') { $pairs[$Matches[1]] = $line }
    }
    $pairs
}

$pending = Read-Pairs $pendingPath
$unknown = $pending.Keys | Where-Object { $_ -notin $allowed }
if ($unknown) { throw ".env.pending memuat kunci yang tidak diizinkan: $($unknown -join ', ')" }
$missing = $allowed | Where-Object { !$pending.Contains($_) -or $pending[$_] -match '=\s*$' }
if ($missing) { throw ".env.pending belum lengkap: $($missing -join ', ')" }

$lines = [Collections.Generic.List[string]](Get-Content -LiteralPath $envPath)
foreach ($key in 'HRIS_POSTGRES_MONTHLY', 'HRIS_MYSQL_MONTHLY') {
    if ($lines | Where-Object { $_ -match "^\s*$key\s*=\s*\S" }) { throw "$key harus kosong: operasi bulanan nonaktif." }
}
foreach ($key in $allowed) {
    $index = $lines.FindIndex({ param($l) $l -match "^\s*$key\s*=" })
    if ($index -ge 0) { $lines[$index] = $pending[$key] } else { $lines.Add($pending[$key]) }
}
# Tulis di folder yang sama agar izin folder diwarisi, lalu ganti secara atomik.
$temp = Join-Path $AgentDir ".env.$([IO.Path]::GetRandomFileName())"
try {
    [IO.File]::WriteAllLines($temp, $lines)
    [IO.File]::Move($temp, $envPath, $true)
} finally {
    if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp }
}
$live = ($lines | Where-Object { $_ -match '^\s*HRIS_LIVE\s*=' } | Select-Object -Last 1) -replace '\s', ''
Write-Host "Kredensial digabung ke .env ($($allowed.Count) kunci). $live"
Write-Host 'Hapus .env.pending setelah Tes sumber dan Periksa tujuan berhasil.'
