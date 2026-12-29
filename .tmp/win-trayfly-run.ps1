# Создаёт задачу (interactive = session 1), запускает, ждёт shot.done.
Remove-Item I:/tmp/shot.done,I:/tmp/shot_trayfly.png,I:/tmp/cap.err -Force -ErrorAction SilentlyContinue
schtasks /delete /tn "LumaTrayFly" /f 2>$null | Out-Null
$action = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -ExecutionPolicy Bypass -File I:/tmp/cap-trayfly.ps1"
$principal = New-ScheduledTaskPrincipal -LogonType Interactive -RunLevel Limited
schtasks /create /tn "LumaTrayFly" /tr "powershell.exe -NoProfile -ExecutionPolicy Bypass -File I:/tmp/cap-trayfly.ps1" /sc once /st 00:00 /rl LIMITED /f | Out-Null
schtasks /run /tn "LumaTrayFly" | Out-Null
# Ждём до 12 c пока shot.done не появится
for ($i=0; $i -lt 24; $i++) {
  Start-Sleep -Milliseconds 500
  if (Test-Path I:/tmp/shot.done) { break }
}
if (Test-Path I:/tmp/shot.done) { Write-Output "CAPTURE DONE"; Get-Content I:/tmp/shot.done } else { Write-Output "TIMEOUT - no shot.done" }
if (Test-Path I:/tmp/cap.err) { Write-Output "--- cap.err ---"; Get-Content I:/tmp/cap.err }
