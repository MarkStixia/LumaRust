$log = "$env:LOCALAPPDATA\LumaRust\lumarust.log"
$hits = Get-Content $log | Select-String -Pattern 'ERROR|WARN|panic|failed|transparent|black|slint'
if ($hits) { $hits | Select-Object -Last 15 | ForEach-Object { Write-Output $_.Line } }
else { Write-Output "no ERROR/WARN/panic/transparent lines" }
