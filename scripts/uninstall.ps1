# Removes the per-user Pilot installation created by scripts\install.ps1.
param()
$ErrorActionPreference = 'Stop'

$installDir = Join-Path $env:LOCALAPPDATA 'Pilot'
$binDir = Join-Path $installDir 'bin'

$shortcutPath = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Pilot.lnk'
if (Test-Path -LiteralPath $shortcutPath) {
    Remove-Item -LiteralPath $shortcutPath -Force
    Write-Host "Odstraněn zástupce: $shortcutPath"
}

$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if ($userPath) {
    $parts = $userPath.Split(';') | Where-Object { $_ -and $_.Trim() -ne '' }
    $kept = @()
    foreach ($part in $parts) {
        if ($part.Trim().TrimEnd('\') -ine $binDir.TrimEnd('\')) { $kept += $part.Trim() }
    }
    $newPath = ($kept -join ';')
    if ($newPath -ne $userPath) {
        [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
        Write-Host "Odstraněno z uživatelské PATH: $binDir"
    }
}

$expectedPrefix = (Join-Path $env:LOCALAPPDATA 'Pilot').TrimEnd('\')
if (Test-Path -LiteralPath $installDir) {
    $resolved = (Resolve-Path -LiteralPath $installDir).Path.TrimEnd('\')
    if ($resolved -ieq $expectedPrefix) {
        Remove-Item -LiteralPath $installDir -Recurse -Force
        Write-Host "Odstraněno: $installDir"
    } else {
        throw "Neočekávaná cesta instalace: $resolved"
    }
}
Write-Host "Pilot odinstalován."
