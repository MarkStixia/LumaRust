$log = "$env:APPDATA\LumaRust\lumarust.log"
if (-not (Test-Path $log)) { $log = "$env:LOCALAPPDATA\LumaRust\lumarust.log" }
if (-not (Test-Path $log)) { Write-Output "NO LOG at $log"; Get-ChildItem "$env:APPDATA\LumaRust","$env:LOCALAPPDATA\LumaRust" -ErrorAction SilentlyContinue | ForEach-Object { $_.FullName }; exit }
Write-Output "LOG: $log"
Get-Content $log -Tail 60 | Select-String -Pattern "settings|toolwindow|sun|icon|centered|popup" -CaseSensitive:$false
