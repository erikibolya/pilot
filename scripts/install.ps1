# Installs Pilot into %LOCALAPPDATA%\Pilot (per-user, no admin needed):
#   - copies dist\pilot.exe (build it first with scripts\build-release.ps1)
#   - adds %LOCALAPPDATA%\Pilot\bin to the user PATH
#   - creates a Start Menu shortcut "Pilot"
param(
    [switch]$NoPath,
    [switch]$NoShortcut
)
$ErrorActionPreference = 'Stop'

$repo = Split-Path -Parent $PSScriptRoot
$distExe = Join-Path $repo 'dist\pilot.exe'
if (-not (Test-Path -LiteralPath $distExe)) {
    throw "Chybí $distExe. Spusť nejdřív: powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1"
}

$installDir = Join-Path $env:LOCALAPPDATA 'Pilot'
$binDir = Join-Path $installDir 'bin'
New-Item -ItemType Directory -Force -Path $binDir | Out-Null

$targetExe = Join-Path $binDir 'pilot.exe'
Copy-Item -LiteralPath $distExe -Destination $targetExe -Force
foreach ($file in @('README.md')) {
    $source = Join-Path $repo $file
    if (Test-Path -LiteralPath $source) {
        Copy-Item -LiteralPath $source -Destination (Join-Path $installDir $file) -Force
    }
}
$plan = Join-Path $repo 'docs\RUST_PLAN.md'
if (Test-Path -LiteralPath $plan) {
    Copy-Item -LiteralPath $plan -Destination (Join-Path $installDir 'RUST_PLAN.md') -Force
}
$uninstall = Join-Path $repo 'scripts\uninstall.ps1'
if (Test-Path -LiteralPath $uninstall) {
    Copy-Item -LiteralPath $uninstall -Destination (Join-Path $installDir 'uninstall.ps1') -Force
}

if (-not $NoPath) {
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if ($null -eq $userPath) { $userPath = '' }
    $parts = $userPath.Split(';') | Where-Object { $_ -and $_.Trim() -ne '' }
    $already = $false
    foreach ($part in $parts) {
        if ($part.Trim().TrimEnd('\') -ieq $binDir.TrimEnd('\')) { $already = $true }
    }
    if (-not $already) {
        $newPath = if ($userPath.Trim() -eq '') { $binDir } elseif ($userPath.TrimEnd(';') -eq '') { $userPath + $binDir } else { $userPath.TrimEnd(';') + ';' + $binDir }
        [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
        Write-Host "Přidáno do uživatelské PATH: $binDir"
    } else {
        Write-Host "V uživatelské PATH už je: $binDir"
    }
    $env:Path = "$binDir;$env:Path"
}

if (-not $NoShortcut) {
    $programs = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
    New-Item -ItemType Directory -Force -Path $programs | Out-Null
    $shortcutPath = Join-Path $programs 'Pilot.lnk'
    $shell = New-Object -ComObject WScript.Shell
    $shortcut = $shell.CreateShortcut($shortcutPath)
    $shortcut.TargetPath = $targetExe
    $shortcut.Arguments = 'app'
    $shortcut.WorkingDirectory = $binDir
    $shortcut.IconLocation = "$targetExe,0"
    $shortcut.Description = 'Pilot - český hlasový a obrazovkový asistent'
    $shortcut.Save()
    Write-Host "Zástupce v Start menu: $shortcutPath"
}

Write-Host "Nainstalováno: $targetExe"
Write-Host "Vyzkoušej v novém terminálu:"
Write-Host "  pilot doctor"
Write-Host '  pilot chip "Ahoj, jsem Pilot"'
Write-Host "  pilot ask ""ahoj"" --provider fake:demo"
Write-Host "  pilot ask ""scroll down"" --provider fake:demo --mode dry-run"
