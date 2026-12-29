$log = "$env:LOCALAPPDATA\LumaRust\lumarust.log"
Write-Output "log exists: $(Test-Path $log)"
$hits = Select-String -Path $log -Pattern "apply_language","GetUserDefaultUILanguage","main start"
Write-Output "hit count: $($hits.Count)"
$hits | Select-Object -Last 8 | ForEach-Object { Write-Output $_.Line }