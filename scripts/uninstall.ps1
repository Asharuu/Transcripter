# Uninstall and cleanup script for Transcripter
$ErrorActionPreference = 'SilentlyContinue'

Write-Host "Starting Transcripter uninstallation & cleanup..." -ForegroundColor Cyan

# 1. Stop running Transcripter processes
$runningProcesses = Get-CimInstance Win32_Process | Where-Object { 
    $_.CommandLine -like "*Transcripter*" -and ($_.Name -match "^(pythonw?|Transcripter)\.exe$") 
}

foreach ($proc in $runningProcesses) {
    Write-Host "Stopping process PID $($proc.ProcessId) ($($proc.Name))..." -ForegroundColor Yellow
    Stop-Process -Id $proc.ProcessId -Force -ErrorAction SilentlyContinue
}

# 2. Remove Windows Startup Registry Entries
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
if (Get-ItemProperty -Path $runKey -Name 'Transcripter' -ErrorAction SilentlyContinue) {
    Remove-ItemProperty -Path $runKey -Name 'Transcripter' -Force
    Write-Host "[OK] Removed from Windows Startup (Run registry)." -ForegroundColor Green
}

$startupApprovedKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run'
if (Get-ItemProperty -Path $startupApprovedKey -Name 'Transcripter' -ErrorAction SilentlyContinue) {
    Remove-ItemProperty -Path $startupApprovedKey -Name 'Transcripter' -Force
    Write-Host "[OK] Removed from StartupApproved registry." -ForegroundColor Green
}

# 3. Remove AppUserModelId & Shell Associations
$aumidKey = 'HKCU:\Software\Classes\AppUserModelId\Asharuu.Transcripter.Desktop.1.0'
if (Test-Path $aumidKey) {
    Remove-Item -Path $aumidKey -Recurse -Force
    Write-Host "[OK] Removed AppUserModelId registry key." -ForegroundColor Green
}

$appKey = 'HKCU:\Software\Classes\Applications\Transcripter.exe'
if (Test-Path $appKey) {
    Remove-Item -Path $appKey -Recurse -Force
    Write-Host "[OK] Removed Applications\Transcripter.exe registry key." -ForegroundColor Green
}

# 4. Remove Start Menu and Desktop Shortcuts
$desktopLnk = Join-Path ([Environment]::GetFolderPath('Desktop')) 'Transcripter.lnk'
if (Test-Path $desktopLnk) {
    Remove-Item -Path $desktopLnk -Force
    Write-Host "[OK] Removed Desktop shortcut: $desktopLnk" -ForegroundColor Green
}

$programsLnk = Join-Path ([Environment]::GetFolderPath('Programs')) 'Transcripter.lnk'
if (Test-Path $programsLnk) {
    Remove-Item -Path $programsLnk -Force
    Write-Host "[OK] Removed Start Menu shortcut: $programsLnk" -ForegroundColor Green
}

# 5. Remove Stored API Credentials in Windows Credential Locker
try {
    & cmdkey /delete:LegacyGeneric:target=TranscripterApp | Out-Null
    & cmdkey /delete:TranscripterApp | Out-Null
    Write-Host "[OK] Removed API credentials from Windows Credential Manager." -ForegroundColor Green
} catch {
    Write-Host "Notice: Credential cleanup passed." -ForegroundColor Gray
}

# 6. Remove AppData roaming configuration / logs / transcripts if exists
$appDataDir = Join-Path $env:APPDATA 'Transcripter'
if (Test-Path $appDataDir) {
    Remove-Item -Path $appDataDir -Recurse -Force
    Write-Host "[OK] Removed AppData directory: $appDataDir" -ForegroundColor Green
}

# 7. Notify Windows Shell of association / icon refresh
try {
    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public class ShellNotifier {
    [DllImport("shell32.dll")]
    public static extern void SHChangeNotify(uint wEventId, uint uFlags, IntPtr dwItem1, IntPtr dwItem2);
}
"@ -ErrorAction SilentlyContinue
    [ShellNotifier]::SHChangeNotify(0x08000000, 0x0000, [IntPtr]::Zero, [IntPtr]::Zero)
    Write-Host "[OK] Windows Shell refreshed." -ForegroundColor Green
} catch {}

Write-Host "`nTranscripter has been successfully uninstalled from Windows system integration!" -ForegroundColor Cyan
