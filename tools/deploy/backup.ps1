# Cadangkan folder HRIS Agent (exe, .env, state/sync.sqlite, log) sebelum mengganti versi.
# Jalankan sebagai Administrator setelah aplikasi ditutup.
param([string]$AgentDir = 'D:\HRISAgent',
      [string]$Destination = "D:\HRISAgent-backup\$(Get-Date -Format yyyyMMdd-HHmmss)")
$ErrorActionPreference = 'Stop'
$AgentDir = (Resolve-Path -LiteralPath $AgentDir).Path
# SQLite yang masih terbuka bisa tersalin setengah jadi.
$running = Get-Process hristrigger -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$AgentDir\*" }
if ($running) { throw "Tutup HRIS Agent (PID $($running.Id -join ', ')) sebelum backup." }
if (Test-Path -LiteralPath $Destination) { throw "Tujuan sudah ada: $Destination" }

New-Item -ItemType Directory -Path $Destination | Out-Null
# Batasi ke Administrators dan SYSTEM sebelum menyalin agar berkas baru mewarisi izin ini.
icacls $Destination /inheritance:r /grant:r '*S-1-5-32-544:(OI)(CI)F' '*S-1-5-18:(OI)(CI)F' | Out-Null
if ($LASTEXITCODE) { throw 'Gagal mengatur izin folder backup.' }

Copy-Item -Path (Join-Path $AgentDir '*') -Destination $Destination -Recurse -Force
$manifest = Get-ChildItem -LiteralPath $AgentDir -Recurse -File -Force | ForEach-Object {
    $relative = $_.FullName.Substring($AgentDir.Length).TrimStart('\')
    $hash = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash
    if ($hash -ne (Get-FileHash -LiteralPath (Join-Path $Destination $relative) -Algorithm SHA256).Hash) {
        throw "Verifikasi gagal: $relative"
    }
    "$hash  $relative"
}
if (!$manifest) { throw "Folder Agent kosong: $AgentDir" }
Set-Content -LiteralPath (Join-Path $Destination 'SHA256SUMS') -Value $manifest
Write-Host "Backup terverifikasi: $($manifest.Count) berkas di $Destination"
