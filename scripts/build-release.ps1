<#
.SYNOPSIS
    Sestaví release binárku pilot.exe a zkopíruje ji do dist\pilot.exe.

.DESCRIPTION
    Funguje z libovolného aktuálního adresáře: kořen repozitáře se odvodí z umístění
    skriptu. Nepotřebuje oprávnění správce.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
#>
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'

# Kořen repozitáře = rodič adresáře scripts\.
$repoRoot = Split-Path -Parent $PSScriptRoot
if (-not (Test-Path (Join-Path $repoRoot 'Cargo.toml'))) {
    throw "Nenašel jsem kořen repozitáře (Cargo.toml) v '$repoRoot'."
}

function Find-Cargo {
    $cmd = Get-Command cargo -ErrorAction SilentlyContinue
    if ($cmd) {
        $path = $cmd.Path
        if (-not $path) { $path = $cmd.Source }
        if ($path -and (Test-Path $path)) { return $path }
    }
    $homeDir = if ($env:USERPROFILE) { $env:USERPROFILE } else { $HOME }
    if ($homeDir) {
        $fallback = Join-Path $homeDir '.cargo\bin\cargo.exe'
        if (Test-Path $fallback) { return $fallback }
    }
    throw "Nenašel jsem cargo v PATH ani v '%USERPROFILE%\.cargo\bin\cargo.exe'. Nainstaluj Rust (rustup) nebo přidej cargo do PATH."
}

$cargo = Find-Cargo
Write-Host "Cargo:  $cargo"

Push-Location $repoRoot
try {
    Write-Host 'Sestavuji release binárku pilot-cli...'
    & $cargo build --release -p pilot-cli
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --release -p pilot-cli selhal (kód $LASTEXITCODE)."
    }

    $exe = Join-Path $repoRoot 'target\release\pilot.exe'
    if (-not (Test-Path $exe)) {
        throw "Chybí sestavená binárka: $exe"
    }

    $dist = Join-Path $repoRoot 'dist'
    New-Item -ItemType Directory -Force -Path $dist | Out-Null
    $target = Join-Path $dist 'pilot.exe'
    Copy-Item -Path $exe -Destination $target -Force

    $version = & $target --version
    if ($LASTEXITCODE -ne 0) {
        $version = '(verzi se nepodařilo zjistit)'
    }
    $versionText = ($version | Out-String).Trim()

    Write-Host ''
    Write-Host "Hotovo:   $target"
    Write-Host ("Velikost: {0:N1} MB" -f ((Get-Item $target).Length / 1MB))
    Write-Host "Verze:    $versionText"
}
finally {
    Pop-Location
}
