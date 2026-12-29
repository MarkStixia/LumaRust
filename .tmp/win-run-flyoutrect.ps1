Remove-Item I:/tmp/shot.done,I:/tmp/shot_flyout_tb.png,I:/tmp/flyout_rect.txt -Force -ErrorAction SilentlyContinue
schtasks /create /tn "LumaFlyRect" /tr "powershell.exe -NoProfile -ExecutionPolicy Bypass -File I:/tmp/cap-flyout-rect.ps1" /sc once /st 00:00 /rl LIMITED /f | Out-Null
schtasks /run /tn "LumaFlyRect" | Out-Null
for ($i=0; $i -lt 24; $i++) { Start-Sleep -Milliseconds 500; if (Test-Path I:/tmp/shot.done) { break } }
if (Test-Path I:/tmp/shot.done) { Write-Output "DONE"; Get-Content I:/tmp/shot.done; Get-Content I:/tmp/flyout_rect.txt } else { Write-Output "TIMEOUT" }
