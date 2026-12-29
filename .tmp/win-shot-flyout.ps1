# QA показать flyout, потом LumaShot target=flyout (session 1).
try { $c=New-Object Net.Sockets.TcpClient("127.0.0.1",47831); $s=$c.GetStream(); $w=New-Object IO.StreamWriter($s); $w.Write("flyout"); $w.Flush(); Start-Sleep -Milliseconds 300; $c.Close(); Write-Output "QA flyout sent" } catch { Write-Output "QA fail: $_" }
Set-Content I:/tmp/shot_target.txt 'flyout' -NoNewline
Remove-Item I:/tmp/shot.done,I:/tmp/shot_flyout.png,I:/tmp/shot_flyout.err,I:/tmp/shot_debug.txt -Force -ErrorAction SilentlyContinue
schtasks /run /tn "LumaShot" | Out-Null
for ($i=0; $i -lt 24; $i++) { Start-Sleep -Milliseconds 500; if (Test-Path I:/tmp/shot.done) { break } }
if (Test-Path I:/tmp/shot.done) { Write-Output "SHOT DONE"; Get-Content I:/tmp/shot_debug.txt -ErrorAction SilentlyContinue } else { Write-Output "TIMEOUT" }
if (Test-Path I:/tmp/shot_flyout.err) { Write-Output "--- err ---"; Get-Content I:/tmp/shot_flyout.err }
