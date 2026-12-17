<#
.SYNOPSIS
    Builds hasty and packs the Windows release zip into dist\.

.DESCRIPTION
    Makes dist\hasty-v<version>-windows-x64.zip with hasty.exe, the
    transcribe.cpp DLLs, the Silero VAD model, the install scripts and the
    docs, plus a .sha256 file the installer checks. Runs in Windows
    PowerShell 5.1 and PowerShell 7.

.EXAMPLE
    .\tools\package.ps1
#>
param([switch]$NoBuild)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $version = (Select-String -Path 'Cargo.toml' -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
    $tag = "v$version"
    if (-not $NoBuild) {
        Get-Process -Name hasty -ErrorAction SilentlyContinue | Stop-Process -Force
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed (exit $LASTEXITCODE)" }
    }

    $name = "hasty-$tag-windows-x64"
    $stage = Join-Path 'dist' $name
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    New-Item -ItemType Directory -Path $stage -Force | Out-Null

    Copy-Item 'target\release\hasty.exe' $stage
    Copy-Item 'vendor\transcribe\bin\*.dll' $stage
    Copy-Item 'assets\silero-vad-v6.2-F32.gguf' $stage
    Copy-Item 'install.ps1', 'uninstall.ps1', 'README.md', 'PARITY.md' $stage

    $zip = Join-Path 'dist' "$name.zip"
    if (Test-Path -LiteralPath $zip) { Remove-Item -LiteralPath $zip -Force }
    # The files sit at the zip's root; install.ps1 also accepts one folder.
    Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip
    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    # Plain ASCII without a BOM, in the `sha256sum` format.
    [IO.File]::WriteAllText((Join-Path $root "$zip.sha256"), "$hash  $name.zip`n", (New-Object Text.ASCIIEncoding))

    $size = [math]::Round((Get-Item -LiteralPath $zip).Length / 1MB, 1)
    Write-Host "$zip ($size MB)"
    Write-Host "$zip.sha256 $hash"
} finally {
    Pop-Location
}
