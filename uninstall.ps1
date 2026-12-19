<#
.SYNOPSIS
    Removes hasty for the current user. Runs in Windows PowerShell 5.1 and PowerShell 7.

.DESCRIPTION
    Stops hasty, turns off "start with Windows", removes the Start menu
    shortcut, the PATH entry and the program folder. Settings, history and
    downloaded models in %APPDATA%\hasty stay unless you pass -Purge. Models
    Handy downloaded into the Hugging Face cache are never touched.

.EXAMPLE
    irm https://raw.githubusercontent.com/chrisfls/hasty/master/uninstall.ps1 | iex

.EXAMPLE
    .\uninstall.ps1 -Purge
#>
param(
    # The folder hasty was installed into.
    [string]$Dir = $env:HASTY_DIR,
    # Also delete %APPDATA%\hasty: settings, history, recordings and models.
    [switch]$Purge
)

function Write-Step([string]$Text) { Write-Host "==> $Text" -ForegroundColor Cyan }

function Uninstall-Hasty {
    $ErrorActionPreference = 'Stop'
    $installDir = $Dir
    if (-not $installDir) { $installDir = Join-Path $env:LOCALAPPDATA 'Programs\hasty' }
    $exe = Join-Path $installDir 'hasty.exe'

    # Only the hasty installed here; a build or another install is left alone.
    $full = [IO.Path]::GetFullPath($exe)
    $mine = { Get-Process -Name hasty -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path -eq $full } }
    if (& $mine) {
        Write-Step 'Stopping hasty'
        & $exe quit 2>$null | Out-Null
        Start-Sleep -Milliseconds 800
        & $mine | Stop-Process -Force
        Start-Sleep -Milliseconds 300
    }

    $run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
    $entry = (Get-ItemProperty -Path $run -Name hasty -ErrorAction SilentlyContinue).hasty
    if ($entry -and $entry.Trim('"') -eq $full) {
        Write-Step 'Turning off start with Windows'
        Remove-ItemProperty -Path $run -Name hasty
    }

    $lnk = Join-Path ([Environment]::GetFolderPath('Programs')) 'hasty.lnk'
    if (Test-Path -LiteralPath $lnk) {
        Write-Step 'Removing the Start menu shortcut'
        Remove-Item -LiteralPath $lnk -Force
    }

    $current = [Environment]::GetEnvironmentVariable('Path', 'User')
    if ($current) {
        $parts = @($current -split ';' | Where-Object { $_ -ne '' })
        $kept = @($parts | Where-Object { $_.TrimEnd('\') -ne $installDir.TrimEnd('\') })
        if ($kept.Count -ne $parts.Count) {
            Write-Step 'Removing hasty from PATH'
            [Environment]::SetEnvironmentVariable('Path', ($kept -join ';'), 'User')
        }
    }

    if (Test-Path -LiteralPath $installDir) {
        Write-Step "Deleting $installDir"
        Remove-Item -LiteralPath $installDir -Recurse -Force
    }

    $data = Join-Path $env:APPDATA 'hasty'
    if ($Purge) {
        if (Test-Path -LiteralPath $data) {
            Write-Step "Deleting $data"
            Remove-Item -LiteralPath $data -Recurse -Force
        }
    } elseif (Test-Path -LiteralPath $data) {
        Write-Host "Kept your settings, history and models in $data (run with -Purge to delete them)."
    }
    Write-Host 'hasty is uninstalled.' -ForegroundColor Green
}

try {
    Uninstall-Hasty
} catch {
    Write-Host "hasty uninstall failed: $($_.Exception.Message)" -ForegroundColor Red
    # Only a script file may exit; under `irm | iex` that would close the shell.
    if ($PSCommandPath) { exit 1 }
}
