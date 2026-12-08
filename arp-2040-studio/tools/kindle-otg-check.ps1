<#
.SYNOPSIS
  Read-only checks for the Kindle USB-host (OTG) test with the Nano RP2040 Connect.

.DESCRIPTION
  Phase "preflight" (Kindle connected to this PC over USB with ADB):
    model, Android API, USB host feature, port role support, Wearables (com.luci.wearables) installed.
  Phase "collect" (after the OTG run, Kindle reconnected to this PC, or reachable via -Serial host:port):
    USB host state, the last USB devices the Kindle saw, and Wearables log lines,
    saved to a timestamped report. Nothing is installed, changed or enabled on the Kindle.

.EXAMPLE
  .\kindle-otg-check.ps1 -Phase preflight
  .\kindle-otg-check.ps1 -Phase collect
#>
param(
  [ValidateSet('preflight', 'collect')] [string] $Phase = 'preflight',
  [string] $Serial = '',
  [string] $OutDir = (Join-Path $PSScriptRoot 'otg-reports')
)
$ErrorActionPreference = 'Stop'

if (-not (Get-Command adb -ErrorAction SilentlyContinue)) { throw 'adb was not found on PATH.' }
$adb = @(); if ($Serial) { $adb = @('-s', $Serial) }
function Invoke-Adb([string[]] $Arguments) { & adb @adb @Arguments 2>&1 | Out-String }

$devices = (& adb devices) -match "`tdevice$"
if (-not $Serial -and $devices.Count -ne 1) {
  throw "Expected exactly one ADB device (found $($devices.Count)). Pass -Serial."
}

$report = [ordered]@{
  phase       = $Phase
  at          = (Get-Date).ToString('yyyy-MM-dd HH:mm:ss zzz')
  model       = (Invoke-Adb @('shell', 'getprop', 'ro.product.model')).Trim()
  api         = (Invoke-Adb @('shell', 'getprop', 'ro.build.version.sdk')).Trim()
  usbHost     = (Invoke-Adb @('shell', 'pm', 'has-feature', 'android.hardware.usb.host')).Trim()
  wearables   = if ((Invoke-Adb @('shell', 'pm', 'list', 'packages', 'com.luci.wearables')) -match 'package:com\.luci\.wearables\b') { 'installed' } else { 'not installed' }
}
$usb = Invoke-Adb @('shell', 'dumpsys', 'usb')
$report.portModes = (($usb -split "`n") | Where-Object { $_ -match 'supported_modes|current_mode|host_connected|data_role' } | ForEach-Object { $_.Trim() } | Select-Object -Unique) -join '; '

if ($Phase -eq 'preflight') {
  $report.ready = ($report.usbHost -eq 'true') -and ($report.wearables -eq 'installed')
  [pscustomobject]$report | Format-List
  if ($report.usbHost -ne 'true') { Write-Warning 'The Kindle does not report USB host support; OTG cannot work.' }
  if ($report.wearables -ne 'installed') { Write-Warning 'Install the Wearables app first: Studio > Mobile > Build, then Install and open Wearables.' }
  Write-Host 'Next: follow docs/KINDLE_OTG_TEST.md (move the Arduino to the OTG adapter), then run -Phase collect.'
  return
}

$report.arduinoSeen = [bool]($usb -match '(?i)2341[:/ _-]+005e|vid=0x2341|Arduino')
$report.usbDeviceLines = (($usb -split "`n") | Where-Object { $_ -match '(?i)2341|arduino|UsbDevice\[' } | Select-Object -First 20 | ForEach-Object { $_.Trim() })
$log = Invoke-Adb @('logcat', '-d', '-t', '2000')
$report.wearablesLog = (($log -split "`n") | Where-Object { $_ -match '(?i)luci\.wearables|Wearables|UsbManager|usb_device' } | Select-Object -Last 60 | ForEach-Object { $_.TrimEnd() })

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$file = Join-Path $OutDir ("kindle-otg-{0}.json" -f (Get-Date -Format 'yyyyMMdd-HHmmss'))
$report | ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8 $file
[pscustomobject]$report | Format-List model, api, usbHost, wearables, portModes, arduinoSeen
Write-Host "Report saved to $file"
