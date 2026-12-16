# Run with pwsh -File after build.ps1
param([switch]$Benchmark,[switch]$OutboxMySql,[switch]$WoowtimeSchema)
if (!$OutboxMySql) { $env:HRIS_FIXTURE_OUTBOX_MYSQL=$null }
elseif (!$env:HRIS_FIXTURE_OUTBOX_MYSQL) { throw 'Set HRIS_FIXTURE_OUTBOX_MYSQL for the disposable MySQL database' }
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot -Parent
Set-Location $root
# Cargo's test executable directory varies between toolchain versions.
$messages = cargo +stable-x86_64-pc-windows-msvc test --release --locked --no-run --message-format=json
if ($LASTEXITCODE) { throw 'Test build failed' }
$binaries = @($messages | ConvertFrom-Json | Where-Object {
    $_.reason -eq 'compiler-artifact' -and $_.profile.test -and
    $_.target.name -eq 'hristrigger' -and $_.executable
} | Select-Object -ExpandProperty executable)
if ($binaries.Count -ne 1) { throw 'Expected one HRIS test executable from Cargo' }
$dir=New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ('hris-'+[guid]::NewGuid().ToString('N')))
$testExe = Join-Path $dir 'hris-tests.exe'
Copy-Item -LiteralPath $binaries[0] -Destination $testExe
Copy-Item -LiteralPath (Join-Path $root 'dist\hris-access.exe') -Destination $dir.FullName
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
$pgVersion = (initdb --version)
if ($LASTEXITCODE -or !($pgVersion -match 'PostgreSQL\) (\d+)\.(\d+)')) { throw 'Unknown initdb version' }
$major = [int]$Matches[1]
if ($major -lt 9 -or ($major -eq 9 -and [int]$Matches[2] -lt 3)) { throw 'PostgreSQL 9.3 or newer required' }
$auth = if ($major -eq 9) { 'md5' } else { 'scram-sha-256' }
Write-Host "Disposable cluster: $pgVersion"
initdb -D $cluster --no-locale -E UTF8 -A $auth -U demo --pwfile=$pwfile | Out-Null
if($LASTEXITCODE){throw 'initdb failed'}
pg_ctl -D $cluster -l (Join-Path $dir 'pg.log') -o "-h 127.0.0.1 -p $port" -w start
if($LASTEXITCODE){throw 'pg_ctl failed'}
try{
    $sql="CREATE TABLE checkinout(userid integer,checktime timestamp,checktype text);
INSERT INTO checkinout VALUES (17,CURRENT_DATE + time '06:45','A'), (18,CURRENT_DATE + time '07:15','B'),
(12, date_trunc('month',CURRENT_DATE) + CASE WHEN extract(day from CURRENT_DATE)=1 THEN interval '1 day' ELSE interval '0 days' END,'A'),
(99, date_trunc('month',CURRENT_DATE)-interval '1 day','A'),
(31,'2001-01-01 09:00:00','B'), (31,'2001-01-01 09:00:00','A'),
(32,'2001-01-01 09:00:00',NULL), (31,'2001-01-02 00:00:00','Z');"
    psql -X -h 127.0.0.1 -p $port -U demo -d postgres -v ON_ERROR_STOP=1 -c $sql
    if($LASTEXITCODE){throw 'fixture setup failed'}
    $env:HRIS_FIXTURE_POSTGRES="postgresql://demo:$env:PGPASSWORD@127.0.0.1:$port/postgres"
    # Dedicated database for queue, grants and rollback tests.
    $pgargs=@('-X','-h','127.0.0.1','-p',$port,'-U','demo','-v','ON_ERROR_STOP=1')
    psql @pgargs -d postgres -c 'CREATE DATABASE outbox_test'
    if($LASTEXITCODE){throw 'Outbox database failed'}
    function Invoke-OutboxScript([string]$Name){
        $user = if ($Name -eq 'verify') { 'agent_reader' } else { 'demo' }
        psql -X -h 127.0.0.1 -p $port -U $user -d outbox_test -v ON_ERROR_STOP=1 -v agent_role=agent_reader -f (Join-Path $root "tools/outbox/$Name.sql") | Out-Null
        if($LASTEXITCODE){throw "Outbox $Name failed"}
    }
    $columns = if ($major -eq 9 -or $WoowtimeSchema) {
        'userid varchar, checktime timestamp, checktype varchar'
    } else { 'userid integer, checktime timestamptz, checktype text' }
    $setup="CREATE TABLE checkinout($columns); CREATE ROLE agent_reader LOGIN PASSWORD '$env:PGPASSWORD';"
    $setup | psql @pgargs -d outbox_test | Out-Null
    if($LASTEXITCODE){throw 'Outbox fixture setup failed'}
    foreach($script in 'inventory','install','grants','verify'){Invoke-OutboxScript $script}
    $env:HRIS_FIXTURE_OUTBOX="postgresql://demo:$env:PGPASSWORD@127.0.0.1:$port/outbox_test"
    # The desktop executable uses the Windows GUI subsystem. Wait before stopping PostgreSQL.
    $stdout = Join-Path $dir 'test-output.txt'
    $stderr = Join-Path $dir 'test-errors.txt'
    # Both Access tests open the same Jet file. Run them sequentially.
    $arguments = '--include-ignored --test-threads=1'
    $env:HRIS_FIXTURE_BENCHMARK = if ($Benchmark) { '1' } else { $null }
    if ($OutboxMySql -or $Benchmark) { $arguments += ' --nocapture' }
    $suite = Start-Process -FilePath $testExe -ArgumentList $arguments -WindowStyle Hidden `
        -Wait -PassThru -RedirectStandardOutput $stdout -RedirectStandardError $stderr
    Get-Content -LiteralPath $stdout, $stderr
    if ($suite.ExitCode -ne 0) { throw "Tests failed with exit code $($suite.ExitCode)" }
    if ($Benchmark) {
        psql -X -h 127.0.0.1 -p $port -U demo -d postgres -v ON_ERROR_STOP=1 -f (Join-Path $root 'tools/explain/woowtime.sql')
        if($LASTEXITCODE){throw 'PostgreSQL EXPLAIN failed'}
        psql -X -h 127.0.0.1 -p $port -U demo -d postgres -v ON_ERROR_STOP=1 -f (Join-Path $PSScriptRoot 'benchmark.sql')
        if($LASTEXITCODE){throw 'PostgreSQL benchmark failed'}
    }
    # Manual retry must keep corrections in review, including with psql 9.3.
    $id = psql @pgargs -d outbox_test -At -c "SELECT min(event_id) FROM hris_agent.attendance_outbox WHERE operation='DELETE' AND status='FAILED'"
    if($LASTEXITCODE -or $id -notmatch '^\d+$'){throw 'Missing correction fixture'}
    $retryScript = Join-Path $root 'tools/outbox/retry.sql'
    psql @pgargs -d outbox_test -v event_id=$id -f $retryScript | Out-Null
    if($LASTEXITCODE){throw 'Correction review failed'}
    $status = psql @pgargs -d outbox_test -At -c "SELECT status FROM hris_agent.attendance_outbox WHERE event_id=$id"
    if($LASTEXITCODE -or $status -ne 'FAILED'){throw 'Correction escaped review'}
    $id = psql @pgargs -d outbox_test -qAt -c "INSERT INTO hris_agent.attendance_outbox(operation,userid,checktime,event_day,status) VALUES('INSERT','0099',now(),current_date,'FAILED') RETURNING event_id"
    if($LASTEXITCODE -or $id -notmatch '^\d+$'){throw 'Missing retry fixture'}
    psql @pgargs -d outbox_test -v event_id=$id -f $retryScript | Out-Null
    if($LASTEXITCODE){throw 'Retry failed'}
    $status = psql @pgargs -d outbox_test -At -c "SELECT status FROM hris_agent.attendance_outbox WHERE event_id=$id"
    if($LASTEXITCODE -or $status -ne 'RETRY'){throw 'Reviewed INSERT not retried'}
    Invoke-OutboxScript 'disable'
    Invoke-OutboxScript 'enable'
    Invoke-OutboxScript 'verify'
    Invoke-OutboxScript 'rollback'
    psql @pgargs -d outbox_test -c "SELECT count(*) AS retained_after_rollback FROM hris_agent.attendance_outbox"
    if($LASTEXITCODE){throw 'Queue retention failed'}
}finally{
    $env:HRIS_FIXTURE_BENCHMARK=$null
    $env:HRIS_FIXTURE_OUTBOX=$null
    pg_ctl -D $cluster -m fast -w stop
    $env:PGPASSWORD=$null
    $env:HRIS_FIXTURE_POSTGRES=$null
    $env:HRIS_FIXTURE=$null
    $env:HRIS_MDB=$null
    Write-Host "Temporary fixtures saved at $dir"
}
