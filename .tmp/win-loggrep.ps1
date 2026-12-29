$ErrorActionPreference = "Continue"
$log = "$env:LOCALAPPDATA\LumaRust\lumarust.log"
Write-Output "=== scan trace (last 90 matching lines) ==="
Get-Content $log |
  Select-String -Pattern 'DDC/CI monitor detected|GetPhysicalMonitorsFromHMONITOR|no DDC/CI brightness|dxva2 GetMonitorBrightness fallback|monitor handle|hardware monitor|final monitor|DDC/CI enumerate failed|QueryDisplayConfig|list_monitors_with_overlay|list_monitors_blocking' |
  Select-Object -Last 90 |
  ForEach-Object { $_.Line }