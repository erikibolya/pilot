# Sestaví release binárky:
#   dist\pilot.exe          - CLI (ask/run/listen/mcp/update/chip/doctor)
#   dist\pilot-desktop.exe  - tray aplikace (Tauri v2 + React settings UI)
# Funguje z libovolného adresáře, nepotřebuje správce.
[CmdletBinding()]
param(
    [switch]$SkipDesktop
)
$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
if (-not (Test-Path (Join-Path $repoRoot 'Cargo.toml'))) {
    throw "Nenašel jsem kořen repozitáře (Cargo.toml) v '$repoRoot'."
}

function Find-Cargo {
    $cmd = Get-Command cargo -ErrorAction SilentlyContinue
    if ($cmd) {
        $path = if ($cmd.Path) { $cmd.Path } else { $cmd.Source }
        if ($path -and (Test-Path $path)) { return $path }
    }
    $homeDir = if ($env:USERPROFILE) { $env:USERPROFILE } else { $HOME }
    if ($homeDir) {
        $fallback = Join-Path $homeDir '.cargo\bin\cargo.exe'
        if (Test-Path $fallback) { return $fallback }
    }
    throw "Nenašel jsem cargo v PATH ani v '%USERPROFILE%\.cargo\bin\cargo.exe'."
}

function Find-Npm {
    $candidates = @()
    $candidates += (Join-Path $repoRoot '.tools\win-x64\node\npm.cmd')
    $candidates += 'D:\dev\Atrium\.tools\win-x64\node\npm.cmd'
    $cmd = Get-Command npm.cmd -ErrorAction SilentlyContinue
    if ($cmd) { $candidates += $cmd.Source }
    $cmd = Get-Command npm -ErrorAction SilentlyContinue
    if ($cmd) { $candidates += $cmd.Source }
    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate)) {
            $nodeDir = Split-Path -Parent $candidate
            if ($nodeDir -and ($env:Path -notlike "*$nodeDir*")) {
                $env:Path = "$nodeDir;$env:Path"
            }
            return $candidate
        }
    }
    throw 'Nenašel jsem npm (Node 24). Nainstaluj Node nebo nastav .tools\win-x64\node\npm.cmd.'
}

$cargo = Find-Cargo
Write-Host "Cargo:  $cargo"

Push-Location $repoRoot
try {
    Write-Host 'Sestavuji release binárku pilot-cli...'
    & $cargo build --release -p pilot-cli
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release -p pilot-cli selhal (kód $LASTEXITCODE)." }
    $cliExe = Join-Path $repoRoot 'target\release\pilot.exe'
    if (-not (Test-Path $cliExe)) { throw "Chybí sestavená binárka: $cliExe" }

    $dist = Join-Path $repoRoot 'dist'
    New-Item -ItemType Directory -Force -Path $dist | Out-Null
    $cliTarget = Join-Path $dist 'pilot.exe'
    Copy-Item -Path $cliExe -Destination $cliTarget -Force

    if (-not $SkipDesktop) {
        $npm = Find-Npm
        Write-Host "Npm:    $npm"
        $desktopDir = Join-Path $repoRoot 'apps\desktop'
        Push-Location $desktopDir
        try {
            if (-not (Test-Path (Join-Path $desktopDir 'node_modules'))) {
                Write-Host 'Instaluji frontend závislosti (npm ci)...'
                & $npm ci
                if ($LASTEXITCODE -ne 0) { throw "npm ci selhal (kód $LASTEXITCODE)." }
            }
            Write-Host 'Sestavuji settings frontend (vite build)...'
            & $npm run build
            if ($LASTEXITCODE -ne 0) { throw "npm run build selhal (kód $LASTEXITCODE)." }
        } finally { Pop-Location }

        $tauriDir = Join-Path $desktopDir 'src-tauri'
        Push-Location $tauriDir
        try {
            Write-Host 'Sestavuji tray aplikaci pilot-desktop (Tauri release)...'
            & $cargo build --release --features tauri/custom-protocol
            if ($LASTEXITCODE -ne 0) { throw "cargo build pilot-desktop selhal (kód $LASTEXITCODE)." }
        } finally { Pop-Location }

        $desktopExe = Join-Path $tauriDir 'target\release\pilot-desktop.exe'
        if (-not (Test-Path $desktopExe)) { throw "Chybí sestavená tray aplikace: $desktopExe" }
        $desktopTarget = Join-Path $dist 'pilot-desktop.exe'
        Copy-Item -Path $desktopExe -Destination $desktopTarget -Force
        Write-Host ("Hotovo:   {0} ({1:N1} MB)" -f $desktopTarget, ((Get-Item $desktopTarget).Length / 1MB))
    }

    $version = & $cliTarget --version
    if ($LASTEXITCODE -ne 0) { $version = '(verzi se nepodařilo zjistit)' }
    Write-Host ''
    Write-Host ("Hotovo:   {0} ({1:N1} MB)" -f $cliTarget, ((Get-Item $cliTarget).Length / 1MB))
    Write-Host "Verze:    $(($version | Out-String).Trim())"
}
finally {
    Pop-Location
}
