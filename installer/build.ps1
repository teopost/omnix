# Compila Omnix in release e crea il setup in dist\Omnix-Setup-<versione>.exe.
# Uso: powershell -File installer\build.ps1
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
$cargo = (Get-Command cargo -ErrorAction SilentlyContinue).Source
if (-not $cargo) { $cargo = "$env:USERPROFILE\.cargo\bin\cargo.exe" }
& $cargo build --release
if ($LASTEXITCODE -ne 0) { throw "cargo build non riuscito" }

$iscc = @(
  "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
  "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
  "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw "Inno Setup 6 non trovato (winget install JRSoftware.InnoSetup)" }

& $iscc /Q "/DAppVersion=$version" installer\omnix.iss
if ($LASTEXITCODE -ne 0) { throw "ISCC non riuscito" }
Get-Item "dist\Omnix-Setup-$version.exe"
