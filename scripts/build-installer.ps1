# Builds dist\Pilot-Setup-<version>.exe with Inno Setup and writes dist\SHA256SUMS.
# Requires Inno Setup 6 (ISCC.exe) and dist\pilot.exe (build-release.ps1 builds it).
param(
    [string]$Version = ''
)
$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent $PSScriptRoot
if ($Version -eq '') {
    $cargoToml = Get-Content -LiteralPath (Join-Path $repo 'Cargo.toml') -Raw -Encoding UTF8
    $m = [regex]::Match($cargoToml, '(?m)^version\s*=\s*"([^"]+)"')
    if (-not $m.Success) { throw 'Nepodařilo se přečíst verzi z Cargo.toml' }
    $Version = $m.Groups[1].Value
}

$isccCandidates = @(
    (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'),
    (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
    (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe')
)
$iscc = $null
foreach ($candidate in $isccCandidates) {
    if ($candidate -and (Test-Path -LiteralPath $candidate)) { $iscc = $candidate; break }
}
if (-not $iscc) {
    throw 'Inno Setup 6 (ISCC.exe) nenalezen. Nainstaluj: winget install JRSoftware.InnoSetup'
}

$distExe = Join-Path $repo 'dist\pilot.exe'
$distDesktop = Join-Path $repo 'dist\pilot-desktop.exe'
if (-not (Test-Path -LiteralPath $distExe) -or -not (Test-Path -LiteralPath $distDesktop)) {
    Write-Host 'dist\pilot.exe nebo dist\pilot-desktop.exe chybí, sestavuji release…'
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'build-release.ps1')
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $distExe) -or -not (Test-Path -LiteralPath $distDesktop)) {
        throw 'build-release.ps1 selhal (chybí pilot.exe nebo pilot-desktop.exe)'
    }
}

if (-not (Test-Path -LiteralPath (Join-Path $repo 'installer\pilot.ico'))) {
    Write-Host 'Chybí installer\pilot.ico, generuji…'
    $python = Join-Path $repo '.venv\Scripts\python.exe'
    if (Test-Path -LiteralPath $python) {
        & $python (Join-Path $PSScriptRoot 'make_icon.py')
    } else {
        throw 'Chybí installer\pilot.ico (spusť .venv\Scripts\python.exe scripts\make_icon.py)'
    }
}

Push-Location $repo
try {
    & $iscc "/DVersion=$Version" "installer\pilot.iss"
    if ($LASTEXITCODE -ne 0) { throw "ISCC selhal (kód $LASTEXITCODE)" }
} finally {
    Pop-Location
}

$installer = Join-Path $repo ("dist\Pilot-Setup-{0}.exe" -f $Version)
if (-not (Test-Path -LiteralPath $installer)) { throw "Instalátor nevznikl: $installer" }

# SHA256SUMS for the in-app updater: "<sha256>  <filename>" lines.
$files = @(
    ("Pilot-Setup-{0}.exe" -f $Version),
    'pilot.exe',
    'pilot-desktop.exe'
)
$lines = @()
foreach ($name in $files) {
    $path = Join-Path (Join-Path $repo 'dist') $name
    if (Test-Path -LiteralPath $path) {
        $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
        $lines += ("{0}  {1}" -f $hash, $name)
    }
}
$sumsPath = Join-Path $repo 'dist\SHA256SUMS'
Set-Content -LiteralPath $sumsPath -Value ($lines -join "`n") -Encoding ASCII -NoNewline

# Update manifest for the in-app updater (UTF-8 without BOM, no trailing newline).
# The detached Ed25519 signature (Pilot-Update.json.sig) is created separately
# by scripts\sign-update-manifest.mjs using PILOT_UPDATE_SIGNING_KEY.
$info = Get-Item -LiteralPath $installer
$installerSha = (Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash.ToLowerInvariant()
$notes = ''
if ($null -ne $env:PILOT_RELEASE_NOTES) { $notes = [string]$env:PILOT_RELEASE_NOTES }
$manifest = [ordered]@{
    version = $Version
    tag = ("v{0}" -f $Version)
    name = ("Pilot {0}" -f $Version)
    notes = $notes
    html_url = ("https://github.com/erikibolya/pilot/releases/tag/v{0}" -f $Version)
    installer = [ordered]@{
        name = ("Pilot-Setup-{0}.exe" -f $Version)
        sha256 = $installerSha
        size = [int64]$info.Length
    }
    published_at = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ', [System.Globalization.CultureInfo]::InvariantCulture)
}
$manifestPath = Join-Path $repo 'dist\Pilot-Update.json'
$manifestJson = $manifest | ConvertTo-Json -Depth 5
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($manifestPath, $manifestJson, $utf8NoBom)

Write-Host ("Hotovo:  {0}" -f $info.FullName)
Write-Host ("Velikost: {0:N1} MB" -f ($info.Length / 1MB))
Write-Host ("SHA256SUMS: {0}" -f $sumsPath)
Write-Host ("Manifest: {0}" -f $manifestPath)
