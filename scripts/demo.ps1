<#
.SYNOPSIS
    Krátké demo Pilota: pošle "ahoj" offline mozku fake:demo.

.DESCRIPTION
    Použije dist\pilot.exe, jinak target\release\pilot.exe; když žádná binárka není
    k dispozici, spustí `cargo run --release -p pilot-cli --`. Funguje z libovolného
    aktuálního adresáře.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\demo.ps1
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
    return $null
}

$askArgs = @('ask', 'ahoj', '--provider', 'fake:demo')

Push-Location $repoRoot
try {
    $distExe = Join-Path $repoRoot 'dist\pilot.exe'
    $releaseExe = Join-Path $repoRoot 'target\release\pilot.exe'

    if (Test-Path $distExe) {
        Write-Host "Pilot: $distExe"
        & $distExe @askArgs
        $code = $LASTEXITCODE
    }
    elseif (Test-Path $releaseExe) {
        Write-Host "Pilot: $releaseExe"
        & $releaseExe @askArgs
        $code = $LASTEXITCODE
    }
    else {
        $cargo = Find-Cargo
        if (-not $cargo) {
            throw "Nenašel jsem pilot.exe ani cargo. Sestav projekt: powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1"
        }
        Write-Host "Pilot: $cargo run --release -p pilot-cli"
        & $cargo run --release -p pilot-cli -- @askArgs
        $code = $LASTEXITCODE
    }
}
finally {
    Pop-Location
}

exit $code
