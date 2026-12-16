# Run with PowerShell 7 after build.ps1. Only the four named files may leave dist.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Version)

$ErrorActionPreference = 'Stop'
$number = '(?:0|[1-9][0-9]*)'
$identifier = "(?:$number|[0-9A-Za-z-]*[A-Za-z-][0-9A-Za-z-]*)"
if ($Version -cnotmatch "\Av?$number\.$number\.$number(?:-$identifier(?:\.$identifier)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?\z") {
    throw 'Expected a version such as v1.0.0 or v1.0.0-rc.1'
}

$dist = Join-Path $PSScriptRoot 'dist'
$names = @('hristrigger.exe', 'hris-access.exe', '.env.example', 'README.md')
$files = foreach ($name in $names) {
    $file = Get-Item -LiteralPath (Join-Path $dist $name) -Force
    if ($file.PSIsContainer -or $file.LinkType -or !$file.Length) {
        throw "Invalid distribution file: $name"
    }
    if ($name -notlike '*.exe') {
        $source = Join-Path $PSScriptRoot $name
        if ((Get-FileHash -LiteralPath $source).Hash -ne (Get-FileHash -LiteralPath $file.FullName).Hash) {
            throw "Run build.ps1 to refresh $name"
        }
    }
    $file
}

$archive = Join-Path $dist "hris-agent-$Version-windows-x64.zip"
$temp = Join-Path $dist ([IO.Path]::GetRandomFileName())
try {
    $zip = [IO.Compression.ZipFile]::Open($temp, 'Create')
    try {
        foreach ($file in $files) {
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $file.FullName, $file.Name)
        }
    } finally {
        $zip.Dispose()
    }

    $zip = [IO.Compression.ZipFile]::OpenRead($temp)
    try {
        if ($zip.Entries.Count -ne $names.Count -or (Compare-Object $names $zip.Entries.FullName -CaseSensitive)) {
            throw 'Unexpected ZIP contents'
        }
        foreach ($file in $files) {
            $stream = $zip.GetEntry($file.Name).Open()
            try {
                if ((Get-FileHash -InputStream $stream).Hash -ne (Get-FileHash -LiteralPath $file.FullName).Hash) {
                    throw "ZIP verification failed: $($file.Name)"
                }
            } finally {
                $stream.Dispose()
            }
        }
    } finally {
        $zip.Dispose()
    }
    [IO.File]::Move($temp, $archive, $true)
} finally {
    if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp }
}
$hash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
$filename = [IO.Path]::GetFileName($archive)
[IO.File]::WriteAllText("$archive.sha256", "$hash  $filename" + [char]10)
Write-Host "Verified $filename ($hash)"
