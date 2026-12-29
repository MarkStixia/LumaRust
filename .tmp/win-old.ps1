$log = "$env:LOCALAPPDATA\LumaRust\lumarust.log"
$lines = Get-Content $log
$old = $lines | Where-Object { $_ -match "2026-12-29T09:47" }
Write-Output "=== OLD run (09:47) final monitor list ==="
$old | Select-String "final monitor list total|hardware monitors collected|final monitor name=" | Select-Object -First 12 | ForEach-Object { $_.Line }
