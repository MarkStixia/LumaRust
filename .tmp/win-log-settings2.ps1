$log = "$env:LOCALAPPDATA\LumaRust\lumarust.log"
Write-Output "=== all settings/popup/centered/icon lines ==="
Get-Content $log | Select-String -Pattern "settings toolwindow|settings centered|popup|sun icon|WM_SETICON|find_settings" -CaseSensitive:$false | Select-Object -Last 20
Write-Output "=== count ==="
(Get-Content $log | Select-String -Pattern "settings toolwindow").Count
