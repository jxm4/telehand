# Builds Telehand and installs it for the current user, then starts it. -Uninstall removes it.
# Run from a normal PowerShell window. Nothing here needs administrator rights.
param([switch]$Uninstall)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$dest = Join-Path $env:LOCALAPPDATA 'Programs\Telehand'
$exe = Join-Path $dest 'telehand.exe'
$menu = [Environment]::GetFolderPath('Programs')
$lnk = Join-Path $menu 'Telehand.lnk'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
if (-not $Uninstall) {
    $env:PATH = "$HOME\.cargo\bin;$env:PATH"
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw 'Build failed' }
}
# Version 1 was called InputHop. Only one of them can be the Bluetooth keyboard, so it goes. Its settings file stays and is read once.
$old = Join-Path $env:LOCALAPPDATA 'Programs\InputHop\inputhop.exe'
Get-Process telehand, inputhop -ErrorAction SilentlyContinue | Where-Object { $_.Path -in $exe, $old } | Stop-Process -Force
Start-Sleep -Milliseconds 500
if ($Uninstall) {
    Remove-ItemProperty $run -Name Telehand -ErrorAction SilentlyContinue
    foreach ($f in $exe, $lnk) { if (Test-Path $f) { Remove-Item $f } }
    Write-Host 'Telehand removed. Settings and log are still in %LOCALAPPDATA%\Telehand.'
    return
}
New-Item -ItemType Directory -Force $dest | Out-Null
Copy-Item target\release\telehand.exe $exe -Force
$s = (New-Object -ComObject WScript.Shell).CreateShortcut($lnk)
$s.TargetPath = $exe; $s.Description = 'Use this PC''s mouse and keyboard on another device'; $s.Save()
if (Test-Path $old) {
    if ((Get-Item $run).GetValue('InputHop')) {
        Set-ItemProperty $run -Name Telehand -Value "`"$exe`" --background"
        Remove-ItemProperty $run -Name InputHop
    }
    foreach ($f in $old, (Join-Path $menu 'InputHop.lnk')) { if (Test-Path $f) { Remove-Item $f } }
}
Start-Process $exe
Write-Host "Telehand installed to $dest and running."
