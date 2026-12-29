$p = Get-Process lumarust -ErrorAction SilentlyContinue
if ($p) {
    Write-Output ("PID=" + $p.Id + " WS_MB=" + [math]::Round($p.WorkingSet64/1MB,1) + " Private_MB=" + [math]::Round($p.PrivateMemorySize64/1MB,1))
} else { Write-Output "lumarust NOT running" }
$log = "$env:LOCALAPPDATA\LumaRust\lumarust.log"
Write-Output "=== monitor name lines ==="
Get-Content $log | Select-String "initial scan monitor name=" | Select-Object -Last 6
Write-Output "=== DDC/EDID detail ==="
Get-Content $log | Select-String "GET_TARGET_NAME|friendly|EDID|device_name" | Select-Object -Last 8
