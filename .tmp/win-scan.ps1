$log = "$env:LOCALAPPDATA\LumaRust\lumarust.log"
$lines = Get-Content $log
$new = $lines | Where-Object { $_ -match "2026-12-29T10:28" }
Write-Output "=== full initial scan block (new run) ==="
$new | Select-String "initial scan|list_monitors|enumerate|backend=|device|DISPLAY|szDevice|gdi" | Select-Object -First 40 | ForEach-Object { $_.Line }
