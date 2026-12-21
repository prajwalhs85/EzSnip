param(
    [switch]$Silent,
    [switch]$PreserveHistory = $true
)

$ErrorActionPreference = "SilentlyContinue"
$installDir = Join-Path $env:LOCALAPPDATA "Programs\EzSnip"
$dataDir = Join-Path $env:LOCALAPPDATA "EzSnip"
$startMenu = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\EzSnip.lnk"
$uninstKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\EzSnip"

Get-Process EzSnip -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 250

Remove-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" -Name "EzSnip" -ErrorAction SilentlyContinue
Remove-Item -Path $startMenu -Force -ErrorAction SilentlyContinue
Remove-Item -Path $uninstKey -Force -ErrorAction SilentlyContinue

$keep = $PreserveHistory
if (-not $Silent -and (Test-Path $dataDir)) {
    Add-Type -AssemblyName System.Windows.Forms
    $ans = [System.Windows.Forms.MessageBox]::Show(
        "Preserve your screenshot history, batches, and settings in:`n$dataDir?",
        "Uninstall EzSnip",
        [System.Windows.Forms.MessageBoxButtons]::YesNo,
        [System.Windows.Forms.MessageBoxIcon]::Question
    )
    $keep = ($ans -eq [System.Windows.Forms.DialogResult]::Yes)
}

if (-not $keep -and (Test-Path $dataDir)) {
    Remove-Item -Path $dataDir -Recurse -Force -ErrorAction SilentlyContinue
}

# Schedule self-cleanup of installDir after this script exits
Start-Process cmd.exe -WindowStyle Hidden -ArgumentList "/c timeout /t 1 /nobreak >nul & rmdir /s /q `"$installDir`""
