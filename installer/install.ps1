param(
    [switch]$Silent,
    [switch]$LaunchAtStartup
)

$ErrorActionPreference = "Stop"
$srcDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$installDir = Join-Path $env:LOCALAPPDATA "Programs\EzSnip"
$startMenu = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\EzSnip.lnk"
$uninstKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\EzSnip"

Get-Process EzSnip -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 200

New-Item -ItemType Directory -Force -Path $installDir | Out-Null
Copy-Item (Join-Path $srcDir "EzSnip.exe") (Join-Path $installDir "EzSnip.exe") -Force
Copy-Item (Join-Path $srcDir "uninstall.ps1") (Join-Path $installDir "uninstall.ps1") -Force
Copy-Item (Join-Path $srcDir "uninstall.cmd") (Join-Path $installDir "uninstall.cmd") -Force
if (Test-Path (Join-Path $srcDir "THIRD_PARTY_NOTICES.txt")) {
    Copy-Item (Join-Path $srcDir "THIRD_PARTY_NOTICES.txt") (Join-Path $installDir "THIRD_PARTY_NOTICES.txt") -Force
}

$exePath = Join-Path $installDir "EzSnip.exe"
$wsh = New-Object -ComObject WScript.Shell
$sc = $wsh.CreateShortcut($startMenu)
$sc.TargetPath = $exePath
$sc.WorkingDirectory = $installDir
$sc.IconLocation = "$exePath,0"
$sc.Description = "EzSnip Screenshot & Batch Capture Utility"
$sc.Save()

New-Item -Path $uninstKey -Force | Out-Null
Set-ItemProperty -Path $uninstKey -Name "DisplayName" -Value "EzSnip"
Set-ItemProperty -Path $uninstKey -Name "DisplayVersion" -Value "1.1.1"
Set-ItemProperty -Path $uninstKey -Name "Publisher" -Value "EzSnip"
Set-ItemProperty -Path $uninstKey -Name "InstallLocation" -Value $installDir
Set-ItemProperty -Path $uninstKey -Name "DisplayIcon" -Value $exePath
Set-ItemProperty -Path $uninstKey -Name "UninstallString" -Value "`"$(Join-Path $installDir 'uninstall.cmd')`""
Set-ItemProperty -Path $uninstKey -Name "NoModify" -Value 1 -Type DWord
Set-ItemProperty -Path $uninstKey -Name "NoRepair" -Value 1 -Type DWord

$settingsFile = Join-Path (Join-Path $env:LOCALAPPDATA "EzSnip") "settings.ini"
$startupExplicitlyDisabled = $false
if (Test-Path $settingsFile) {
    $rawSettings = Get-Content -LiteralPath $settingsFile -ErrorAction Stop
    if ($rawSettings -match '^\s*launch_at_startup\s*=\s*false\s*$') {
        $startupExplicitlyDisabled = $true
    }
}

$runKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
if (-not $startupExplicitlyDisabled) {
    if (-not (Test-Path $runKey)) { New-Item -Path $runKey | Out-Null }
    Set-ItemProperty -Path $runKey -Name "EzSnip" -Value "`"$exePath`" --minimized"
} else {
    Remove-ItemProperty -Path $runKey -Name "EzSnip" -ErrorAction SilentlyContinue
}

if (-not $Silent) {
    Add-Type -AssemblyName System.Windows.Forms
    $res = [System.Windows.Forms.MessageBox]::Show(
        "EzSnip v1.1.1 installed to:`n$installDir`n`nLaunch EzSnip silently in the system tray now?",
        "EzSnip Setup",
        [System.Windows.Forms.MessageBoxButtons]::YesNo,
        [System.Windows.Forms.MessageBoxIcon]::Information
    )
    if ($res -eq [System.Windows.Forms.DialogResult]::Yes) {
        Start-Process $exePath -ArgumentList "--minimized"
    }
}
