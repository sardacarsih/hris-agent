# Run with pwsh -File after build.ps1
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot -Parent
Set-Location $root
$target=if($env:CARGO_TARGET_DIR){$env:CARGO_TARGET_DIR}else{Join-Path $root 'target'}
$dir=New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ('hris-'+[guid]::NewGuid().ToString('N')))
$env:HRIS_FIXTURE='1'
$env:HRIS_MDB=Join-Path $dir 'demo.mdb'
& "$env:SystemRoot\SysWOW64\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -File "$PSScriptRoot\access.ps1"
if($LASTEXITCODE){throw 'MDB fixture failed'}
$probe=[Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,0)
$probe.Start()
$port=$probe.LocalEndpoint.Port
$probe.Stop()
$cluster=Join-Path $dir 'db'
$pwfile=Join-Path $dir 'pgpw'
$env:PGPASSWORD=[guid]::NewGuid().ToString('N')
Set-Content -LiteralPath $pwfile -Value $env:PGPASSWORD -Encoding ascii
initdb -D $cluster --no-locale -E UTF8 -A scram-sha-256 -U demo --pwfile=$pwfile | Out-Null
if($LASTEXITCODE){throw 'initdb failed'}
pg_ctl -D $cluster -l (Join-Path $dir 'pg.log') -o "-h 127.0.0.1 -p $port" -w start
if($LASTEXITCODE){throw 'pg_ctl failed'}
try{
    $sql="CREATE TABLE checkinout(userid integer,checktime timestamp,checktype text);
INSERT INTO checkinout VALUES (17,CURRENT_DATE + time '06:45','A'), (18,CURRENT_DATE + time '07:15','B'),
(12, date_trunc('month',CURRENT_DATE) + CASE WHEN extract(day from CURRENT_DATE)=1 THEN interval '1 day' ELSE interval '0 days' END,'A'),
(99, date_trunc('month',CURRENT_DATE)-interval '1 day','A');"
    psql -X -h 127.0.0.1 -p $port -U demo -d postgres -v ON_ERROR_STOP=1 -c $sql
    if($LASTEXITCODE){throw 'fixture setup failed'}
    $env:HRIS_FIXTURE_POSTGRES="postgresql://demo:$env:PGPASSWORD@127.0.0.1:$port/postgres"
    New-Item -ItemType Directory -Force -Path "$target\release\deps" | Out-Null
    Copy-Item "$target\i686-pc-windows-msvc\release\hris-access.exe" "$target\release\deps\hris-access.exe"
    cargo +stable-x86_64-pc-windows-msvc test --release --locked -- --include-ignored
    if($LASTEXITCODE){throw 'Tests failed'}
}finally{
    pg_ctl -D $cluster -m fast -w stop
    $env:PGPASSWORD=$null
    $env:HRIS_FIXTURE_POSTGRES=$null
    $env:HRIS_FIXTURE=$null
    $env:HRIS_MDB=$null
    Write-Host "Temporary fixtures saved at $dir"
}
