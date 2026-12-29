# Session 0: QA показать flyout (pin), затем target=full для LumaShot.
try {
  $c = New-Object Net.Sockets.TcpClient("127.0.0.1", 47831)
  $s = $c.GetStream(); $w = New-Object IO.StreamWriter($s)
  $w.Write("flyout"); $w.Flush(); Start-Sleep -Milliseconds 300; $c.Close()
  Write-Output "QA flyout sent"
} catch { Write-Output "QA fail: $_" }
Set-Content I:/tmp/shot_target.txt 'full' -NoNewline
Remove-Item I:/tmp/shot.done,I:/tmp/shot_full.png -Force -ErrorAction SilentlyContinue
schtasks /run /tn "LumaShot" | Out-Null
for ($i=0; $i -lt 24; $i++) { Start-Sleep -Milliseconds 500; if (Test-Path I:/tmp/shot.done) { break } }
if (Test-Path I:/tmp/shot.done) { Write-Output "SHOT DONE"; Get-Content I:/tmp/shot.done } else { Write-Output "TIMEOUT" }
