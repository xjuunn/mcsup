#Requires -Version 5.1
<#
.SYNOPSIS
    Install mcsup from GitHub Releases on Windows.

.DESCRIPTION
    Downloads the mcsup binary for the current machine, verifies it against the
    published SHA256SUMS, installs it, and adds the install directory to the user
    PATH.

.EXAMPLE
    irm https://raw.githubusercontent.com/xjuunn/mcsup/master/install.ps1 | iex

.EXAMPLE
    $env:MCSUP_VERSION = '0.1.1'
    irm https://raw.githubusercontent.com/xjuunn/mcsup/master/install.ps1 | iex

.PARAMETER Version
    Version to install, for example 0.1.1. Defaults to $env:MCSUP_VERSION or the
    latest release.

.PARAMETER InstallDir
    Install directory. Defaults to $env:MCSUP_INSTALL_DIR or
    $env:LOCALAPPDATA\Programs\mcsup.
#>
[CmdletBinding()]
param(
    [string]$Version = $env:MCSUP_VERSION,
    [string]$InstallDir = $env:MCSUP_INSTALL_DIR
)

$ErrorActionPreference = 'Stop'

$Repo = if ($env:MCSUP_REPO) { $env:MCSUP_REPO } else { 'xjuunn/mcsup' }
$Bin = 'mcsup'

function Fail([string]$Message) {
    throw "$Bin: $Message"
}

if (-not $Version) {
    Write-Host "Resolving latest $Bin release..."
    $Release = Invoke-RestMethod `
        -Uri "https://api.github.com/repos/$Repo/releases/latest" `
        -Headers @{ 'User-Agent' = 'mcsup-installer' }
    $Version = $Release.tag_name
}
$Version = $Version -replace '^[vV]', ''
if (-not $Version) {
    Fail 'invalid version'
}

switch ($env:PROCESSOR_ARCHITECTURE) {
    'AMD64' { $TargetArch = 'amd64' }
    'ARM64' {
        Write-Warning 'Only the amd64 build is published; installing it for x64 emulation.'
        $TargetArch = 'amd64'
    }
    default { Fail "unsupported architecture: $env:PROCESSOR_ARCHITECTURE" }
}

$Asset = "$Bin`_$Version`_windows_$TargetArch"
$Base = "https://github.com/$Repo/releases/download/v$Version"
$Url = "$Base/$Asset"
$SumsUrl = "$Base/SHA256SUMS"

if (-not $InstallDir) {
    $InstallDir = Join-Path $env:LOCALAPPDATA 'Programs\mcsup'
}

$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ([System.IO.Path]::GetRandomFileName())
New-Item -ItemType Directory -Path $TempDir | Out-Null

try {
    Write-Host "Downloading $Bin $Version (windows/$TargetArch)..."
    $AssetPath = Join-Path $TempDir $Asset
    $SumsPath = Join-Path $TempDir 'SHA256SUMS'
    Invoke-WebRequest -Uri $Url -OutFile $AssetPath -UseBasicParsing
    Invoke-WebRequest -Uri $SumsUrl -OutFile $SumsPath -UseBasicParsing

    $Expected = $null
    foreach ($Line in Get-Content -Path $SumsPath) {
        $Parts = $Line -split '\s+', 2
        if ($Parts.Count -eq 2 -and ($Parts[1] -replace '^\*', '') -eq $Asset) {
            $Expected = $Parts[0].ToLowerInvariant()
            break
        }
    }
    if (-not $Expected) {
        Fail "no checksum found for $Asset"
    }

    $Actual = (Get-FileHash -Path $AssetPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($Actual -ne $Expected) {
        Fail "checksum mismatch for $Asset"
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    $Destination = Join-Path $InstallDir "$Bin.exe"
    Copy-Item -Path $AssetPath -Destination $Destination -Force

    $UserPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    $Entries = @()
    if ($UserPath) {
        $Entries = $UserPath -split ';'
    }
    if ($Entries -notcontains $InstallDir) {
        $NewPath = (@($Entries | Where-Object { $_ }) + $InstallDir) -join ';'
        [Environment]::SetEnvironmentVariable('Path', $NewPath, 'User')
        Write-Host "Added $InstallDir to the user PATH."
    }
    $env:Path = "$env:Path;$InstallDir"

    Write-Host "Installed $Bin $Version to $Destination"
    Write-Host "Open a new terminal, then run: $Bin --version"
}
finally {
    Remove-Item -Path $TempDir -Recurse -Force -ErrorAction SilentlyContinue
}
