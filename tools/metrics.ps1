# Read rotated sync logs locally. No row payloads are required.
param([Parameter(Mandatory)][string]$StateDir)
$ErrorActionPreference='Stop'
$records = foreach ($name in 'sync.log.3','sync.log.2','sync.log.1','sync.log') {
    $path = Join-Path $StateDir $name
    if (!(Test-Path -LiteralPath $path)) { continue }
    foreach ($line in Get-Content -LiteralPath $path) {
        if ($line -match '^\S+ (Daily|Monthly) KANPUS \S+ (\w+) metrics=(\[.*\]) berhasil=\d+ gagal_atau_belum_terkonfirmasi=(\d+)$') {
            $mode,$job,$failed = $Matches[1],$Matches[2],$Matches[4]
            foreach ($sample in ($Matches[3] | ConvertFrom-Json)) {
                [pscustomobject]@{Mode=$mode;Job=$job;Failed=$failed;Stage=$sample.stage;Us=$sample.us
                    Read=$sample.read;Written=$sample.written;Skipped=$sample.skipped;Sql=$sample.sql}
            }
        }
    }
}
$records | Group-Object Mode,Job,Failed,Stage | ForEach-Object {
    $g=$_.Group
    $values=@($g.Us | Sort-Object)
    [pscustomobject]@{
        Mode=$g[0].Mode;Job=$g[0].Job;Failed=$g[0].Failed;Stage=$g[0].Stage;N=$values.Count
        P50ms=$values[[math]::Ceiling(0.5*$values.Count)-1]/1000
        P95ms=$values[[math]::Ceiling(0.95*$values.Count)-1]/1000
        Read=($g.Read | Measure-Object -Sum).Sum
        Written=($g.Written | Measure-Object -Sum).Sum
        Skipped=($g.Skipped | Measure-Object -Sum).Sum
        SQL=($g.Sql | Measure-Object -Sum).Sum
    }
}
