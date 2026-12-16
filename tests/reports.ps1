# Compare Oracle reports with a sibling checkout of the original VB sources.
param([string]$Legacy=(Split-Path (Split-Path $PSScriptRoot -Parent) -Parent))
$ErrorActionPreference='Stop'
function Confirm-Report([string]$Name,[string]$Sql,[string]$Site){
    $folder = if ($Name -in 'monthly','daily') { 'baseline' } else { '..\sql' }
    $template=Get-Content -LiteralPath (Join-Path $PSScriptRoot "$folder\$Name.sql") -Raw
    $orig=$Sql.Replace("'{tglawal}'",':tglawal').Replace("'{tglakhir}'",':tglakhir').Replace("'{periode}'",':periode').Replace("'{iddata}'",':site')
    if($Site){$orig=$orig.Replace("'$Site'",':site')}
    # Normalize only the deliberate changes in the Rust templates.
    $orig=$orig.Replace("TO_CHAR(DN.Tanggal, 'DY', 'NLS_DATE_LANGUAGE=INDONESIAN') NOT IN ('MINGGU')","DN.Tanggal - TRUNC(DN.Tanggal, 'IW') <> 6")
    $orig=$orig.Replace("TO_CHAR(DN.Tanggal, 'DY', 'NLS_DATE_LANGUAGE=INDONESIAN') IN ('MINGGU')","DN.Tanggal - TRUNC(DN.Tanggal, 'IW') = 6")
    if($Name -in 'monthly','daily'){
        $orig=$orig -creplace '(?s)SELECT TRUNC\(SYSDATE.*?FROM dual',"SELECT TO_DATE(:tglawal,'DD-MM-YYYY') AS StartDate, TO_DATE(:tglakhir,'DD-MM-YYYY') AS EndDate FROM dual"
        $orig=$orig.Replace("AND B.NONAKTIF = 'T'","AND B.NONAKTIF = 'T' AND B.IDDATA = :site").Replace("|| 'KANPUS'","|| :site")
    }
    if($Name -eq 'estate'){
        $orig=$orig.Replace("> '07:01:00'",">= '07:01:00'").Replace("F.ABSENSI < ","F.ABSENSI <= ")
        $orig=$orig.Replace("CASE TO_CHAR(TANGGAL, 'D', 'NLS_DATE_LANGUAGE=ENGLISH')","CASE MOD(TANGGAL - TRUNC(TANGGAL, 'IW') + 1, 7) + 1")
        $orig=$orig -creplace "WHEN '([1-7])' THEN",'WHEN $1 THEN'
    }
    if(($orig.Trim() -replace '\s+',' ') -cne ($template.Trim() -replace '\s+',' ')){throw "SQL mismatch $Name $Site"}
    Write-Host "OK $Name $Site"
}
foreach($source in 'Form1','hristriggerkanpus'){
    $vb=Get-Content -LiteralPath (Join-Path $Legacy "$source.vb") -Raw
    $sql=[regex]::Match($vb,'(?s)Dim query As String = "\s*(WITH DateRange.*?)"').Groups[1].Value
    $name=if($source -eq 'Form1'){'monthly'}else{'daily'}
    Confirm-Report $name $sql ''
}
$vb=Get-Content -LiteralPath (Join-Path $Legacy 'hristriggerkebun.vb') -Raw
$queries=[regex]::Matches($vb,'(?s)Dim sql As String = \$"(WITH DateRange.*?)"')
$sites='KSKINTI','KSKBBL','KSKPKS','FSLKEBUN','FSKPKS','FBNPAHLAWAN','KSKPKS'
if($queries.Count -ne $sites.Length){throw 'Unexpected query count'}
for($i=0;$i -lt $sites.Length;$i++){
    $name=if($i -eq 5){'fbn'}else{'estate'}
    Confirm-Report $name $queries[$i].Groups[1].Value $sites[$i]
}
