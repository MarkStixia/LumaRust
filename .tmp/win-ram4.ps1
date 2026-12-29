$p = Get-Process lumarust -ErrorAction SilentlyContinue
if ($p) { Write-Output ("RAM PID=" + $p.Id + " WS_MB=" + [math]::Round($p.WorkingSet64/1MB,1) + " Private_MB=" + [math]::Round($p.PrivateMemorySize64/1MB,1)) } else { Write-Output "RAM: lumarust NOT running" }
$log = "$env:LOCALAPPDATA\LumaRust\lumarust.log"
Write-Output "=== GET_TARGET_NAME warnings in NEW run (10:28) ==="
$lines = Get-Content $log
$new = $lines | Where-Object { $_ -match "2026-12-29T10:28" }
$gw = $new | Select-String "GET_TARGET_NAME"
if ($gw) { $gw | Select-Object -Last 5 } else { Write-Output "(no GET_TARGET_NAME warnings in new run)" }
Write-Output "=== all monitor names in NEW run ==="
$new | Select-String "initial scan monitor name=" | ForEach-Object { $_.Line }
