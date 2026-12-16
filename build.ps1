# Build from a Windows machine with VS C++ tools and both Rust MSVC targets installed.
$ErrorActionPreference='Stop'
Set-Location -LiteralPath $PSScriptRoot
if(!$env:CARGO_TARGET_DIR){$env:CARGO_TARGET_DIR=Join-Path $PSScriptRoot 'target'}
$target=$env:CARGO_TARGET_DIR
cargo +stable-x86_64-pc-windows-msvc build --release --locked
if($LASTEXITCODE){throw 'Desktop build failed'}
cargo +stable-x86_64-pc-windows-msvc build --manifest-path access/Cargo.toml --target i686-pc-windows-msvc --release --locked
if($LASTEXITCODE){throw 'Access build failed'}
New-Item -ItemType Directory -Path dist -Force | Out-Null
Copy-Item -LiteralPath "$target\release\hristrigger.exe","$target\i686-pc-windows-msvc\release\hris-access.exe",'.env.example','README.md' -Destination dist
Write-Host "Windows binaries ready in $PSScriptRoot\dist"
