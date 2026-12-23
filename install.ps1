<#
.SYNOPSIS
    Installs hasty for the current user. Runs in Windows PowerShell 5.1 and PowerShell 7.

.DESCRIPTION
    Downloads a hasty release from GitHub, unpacks it into
    %LOCALAPPDATA%\Programs\hasty, adds that folder to the user PATH, adds a
    Start menu shortcut and starts hasty. No administrator rights are needed.
    Running it again updates hasty in place; settings, history and models in
    %APPDATA%\hasty are kept.

    The release comes from https://github.com/chrisfls/hasty/releases.

.EXAMPLE
    irm https://raw.githubusercontent.com/chrisfls/hasty/master/install.ps1 | iex

.EXAMPLE
    .\install.ps1 -Version v0.1.0 -NoStart

.EXAMPLE
    .\install.ps1 -Zip .\dist\hasty-v0.1.0-windows-x64.zip
#>
param(
    # A release tag such as v0.1.0. The newest release when empty.
    [string]$Version = $env:HASTY_VERSION,
    # Install from this zip instead of downloading one.
    [string]$Zip = $env:HASTY_ZIP,
    # Where hasty goes.
    [string]$Dir = $env:HASTY_DIR,
    [switch]$NoPath,
    [switch]$NoShortcut,
    [switch]$NoStart
)

$Repo = 'chrisfls/hasty'

function Write-Step([string]$Text) { Write-Host "==> $Text" -ForegroundColor Cyan }

function Get-AssetName([string]$Tag) { "hasty-$Tag-windows-x64.zip" }

# Downloads the release zip (and its checksum) into $Into and returns its path.
function Get-Release([string]$Tag, [string]$Into) {
    $headers = @{ 'User-Agent' = 'hasty-installer'; 'Accept' = 'application/vnd.github+json' }
    if ($Tag) {
        $api = "https://api.github.com/repos/$Repo/releases/tags/$Tag"
    } else {
        $api = "https://api.github.com/repos/$Repo/releases/latest"
    }
    $release = Invoke-RestMethod -Uri $api -Headers $headers -UseBasicParsing
    $asset = $release.assets | Where-Object { $_.name -like 'hasty-*-windows-x64.zip' } | Select-Object -First 1
    if (-not $asset) { throw "release $($release.tag_name) has no Windows zip" }
    $out = Join-Path $Into $asset.name
    Write-Step "Downloading $($asset.name)"
    Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $out -UseBasicParsing
    $sum = $release.assets | Where-Object { $_.name -eq "$($asset.name).sha256" } | Select-Object -First 1
    if ($sum) {
        Invoke-WebRequest -Uri $sum.browser_download_url -OutFile "$out.sha256" -UseBasicParsing
    }
    return $out
}

function Test-Checksum([string]$File) {
    $sumFile = "$File.sha256"
    if (-not (Test-Path -LiteralPath $sumFile)) {
        Write-Host '    no checksum file next to the zip; skipping the check' -ForegroundColor Yellow
        return
    }
    $expected = ((Get-Content -LiteralPath $sumFile -Raw).Trim() -split '\s+')[0].ToLowerInvariant()
    $actual = (Get-FileHash -LiteralPath $File -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($expected -ne $actual) {
        throw "Checksum mismatch for $(Split-Path -Leaf $File): expected $expected, got $actual"
    }
    Write-Host '    sha256 ok'
}

# The hasty processes started from $InstallDir. One started from elsewhere
# (a build, another install) is left alone.
function Get-HastyIn([string]$InstallDir) {
    $exe = [IO.Path]::GetFullPath((Join-Path $InstallDir 'hasty.exe'))
    Get-Process -Name hasty -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path -eq $exe }
}

function Stop-Hasty([string]$InstallDir) {
    if (-not (Get-HastyIn $InstallDir)) {
        if (Get-Process -Name hasty -ErrorAction SilentlyContinue) {
            Write-Host '    another hasty is running from elsewhere; quit it to use this one' -ForegroundColor Yellow
        }
        return $false
    }
    Write-Step 'Stopping the running hasty'
    # Ask it to quit cleanly first, so it saves its state.
    & (Join-Path $InstallDir 'hasty.exe') quit 2>$null | Out-Null
    # It first finishes the text of what was just said.
    # The settings panel, or the hasty that runs this update, stays until it is
    # stopped below, so ask for the one in the tray.
    Start-Sleep -Milliseconds 500
    for ($i = 0; $i -lt 40 -and "$(& (Join-Path $InstallDir 'hasty.exe') status 2>$null)" -match ' is running'; $i++) { Start-Sleep -Milliseconds 250 }
    Get-HastyIn $InstallDir | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 300
    return $true
}

# Copies the new files over the old ones. When one cannot be written, such as
# while a virus scanner reads it, it tries again, and at last puts the old
# files back.
function Copy-Files([string]$From, [string]$To, [string]$Backup) {
    New-Item -ItemType Directory -Path $To -Force | Out-Null
    New-Item -ItemType Directory -Path $Backup | Out-Null
    foreach ($new in Get-ChildItem -LiteralPath $From) {
        $old = Join-Path $To $new.Name
        if (Test-Path -LiteralPath $old) { Copy-Item -LiteralPath $old -Destination $Backup -Recurse -Force }
    }
    for ($try = 1; ; $try++) {
        try {
            Copy-Item -Path (Join-Path $From '*') -Destination $To -Recurse -Force
            return
        } catch {
            if ($try -lt 5) { Start-Sleep -Seconds 1; continue }
            Copy-Item -Path (Join-Path $Backup '*') -Destination $To -Recurse -Force -ErrorAction SilentlyContinue
            throw
        }
    }
}

function Add-UserPath([string]$Folder) {
    $current = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (-not $current) { $current = '' }
    $parts = @($current -split ';' | Where-Object { $_ -ne '' })
    if ($parts -contains $Folder) {
        Write-Host "    $Folder is already on PATH"
    } else {
        [Environment]::SetEnvironmentVariable('Path', ((@($parts) + $Folder) -join ';'), 'User')
        Write-Host "    added $Folder to the user PATH (new terminals will see it)"
    }
    if (($env:Path -split ';') -notcontains $Folder) { $env:Path = "$env:Path;$Folder" }
}

function New-Shortcut([string]$Exe) {
    $programs = [Environment]::GetFolderPath('Programs')
    $lnk = Join-Path $programs 'hasty.lnk'
    $shell = New-Object -ComObject WScript.Shell
    $s = $shell.CreateShortcut($lnk)
    $s.TargetPath = $Exe
    $s.WorkingDirectory = Split-Path -Parent $Exe
    $s.Description = 'hasty: local push-to-talk dictation'
    $s.Save()
    Write-Host "    $lnk"
}

function Install-Hasty {
    $ErrorActionPreference = 'Stop'
    # Invoke-WebRequest draws a slow progress bar in Windows PowerShell 5.1.
    $ProgressPreference = 'SilentlyContinue'
    # Windows PowerShell 5.1 may default to TLS 1.0, which GitHub refuses.
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    if ([Environment]::OSVersion.Platform -ne 'Win32NT') { throw 'This installer is for Windows. hasty is only tested on Windows for now.' }
    if (-not [Environment]::Is64BitOperatingSystem) { throw 'hasty needs 64-bit Windows.' }

    $installDir = $Dir
    if (-not $installDir) { $installDir = Join-Path $env:LOCALAPPDATA 'Programs\hasty' }
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("hasty-install-" + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        if ($Zip) {
            $zipPath = (Resolve-Path -LiteralPath $Zip).Path
            Write-Step "Installing from $zipPath"
        } else {
            $zipPath = Get-Release $Version $tmp
        }
        Test-Checksum $zipPath

        Write-Step 'Unpacking'
        $unpacked = Join-Path $tmp 'unpacked'
        Expand-Archive -LiteralPath $zipPath -DestinationPath $unpacked -Force
        # Accept a zip with the files at its root or inside one folder.
        $source = $unpacked
        if (-not (Test-Path -LiteralPath (Join-Path $source 'hasty.exe'))) {
            $inner = Get-ChildItem -LiteralPath $unpacked -Directory | Select-Object -First 1
            if ($inner -and (Test-Path -LiteralPath (Join-Path $inner.FullName 'hasty.exe'))) { $source = $inner.FullName }
        }
        if (-not (Test-Path -LiteralPath (Join-Path $source 'hasty.exe'))) { throw 'The zip holds no hasty.exe' }

        $wasRunning = Stop-Hasty $installDir

        Write-Step "Copying to $installDir"
        $exe = Join-Path $installDir 'hasty.exe'
        try {
            Copy-Files $source $installDir (Join-Path $tmp 'old')
        } catch {
            if ($wasRunning -and -not $NoStart) { Start-Process -FilePath $exe }
            throw
        }

        if (-not $NoPath) {
            Write-Step 'Adding hasty to PATH'
            Add-UserPath $installDir
        }
        if (-not $NoShortcut) {
            Write-Step 'Adding a Start menu shortcut'
            New-Shortcut $exe
        }

        $version = (& $exe version 2>$null | Select-Object -First 1)
        if (-not $version) { $version = 'hasty' }
        Write-Host ''
        Write-Host "Installed $version in $installDir" -ForegroundColor Green

        if (-not $NoStart) {
            Start-Process -FilePath $exe
            if ($wasRunning) { Write-Host 'hasty restarted in the tray.' } else { Write-Host 'hasty is running in the tray. Hold Ctrl+Space and speak.' }
        }
        Write-Host ''
        Write-Host 'Next:'
        Write-Host '  hasty settings          open the settings panel'
        Write-Host '  hasty help              every command'
        Write-Host '  hasty skill install     let Claude Code configure hasty from the terminal'
        Write-Host '  uninstall: run uninstall.ps1 from the release or the repository'
    } finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

# A function call, not a bare script body, so `irm | iex` never runs `exit`
# in the caller's shell; errors print in red instead.
try {
    Install-Hasty
} catch {
    Write-Host "hasty install failed: $($_.Exception.Message)" -ForegroundColor Red
    # Only a script file may exit; under `irm | iex` that would close the shell.
    if ($PSCommandPath) { exit 1 }
}
