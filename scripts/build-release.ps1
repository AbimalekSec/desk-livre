# Builds the Windows release: tests, release exe, installer and portable zip.
# Usage: powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$app = Join-Path $root "app"
$dist = Join-Path $root "dist"

$version = (Select-String -Path (Join-Path $app "Cargo.toml") -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value

Push-Location $app
try {
    cargo test
    if ($LASTEXITCODE -ne 0) { throw "os testes falharam" }
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "a compilação falhou" }
} finally {
    Pop-Location
}

$iscc = @(
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw "Inno Setup 6 não encontrado" }

New-Item -ItemType Directory -Force $dist | Out-Null
& $iscc (Join-Path $root "installer\DeskLivre.iss")
if ($LASTEXITCODE -ne 0) { throw "o instalador falhou" }

Copy-Item (Join-Path $app "README.md"), (Join-Path $root "LICENSE"), (Join-Path $app "target\release\desk-livre.exe") $dist -Force
Compress-Archive -Path (Join-Path $dist "desk-livre.exe"), (Join-Path $dist "README.md"), (Join-Path $dist "LICENSE") `
    -DestinationPath (Join-Path $dist "DeskLivre-$version-portable.zip") -Force

Get-ChildItem $dist | Select-Object Name, Length
