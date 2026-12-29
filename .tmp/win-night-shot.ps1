# Trigger QA night-click via TCP 47831, then screenshot the flyout ~1s later
# (toast auto-clears after 3s, so capture it while visible).
$ErrorActionPreference = "Stop"
$OUT = "I:/tmp"

# Clean previous shot artifacts.
Remove-Item "$OUT/shot.done","$OUT/shot_debug.txt","$OUT/shot_flyout.png","$OUT/shot_flyout.err" -ErrorAction SilentlyContinue

# Send night-click to the QA listener.
$c = New-Object Net.Sockets.TcpClient("127.0.0.1", 47831)
$s = $c.GetStream()
$w = New-Object IO.StreamWriter($s)
$w.Write("night-click")
$w.Flush()
$c.Close()
"sent night-click" | Out-File "$OUT/night_click_sent.txt" -Encoding ascii

Start-Sleep -Milliseconds 900

# Run the screenshot task (Session 1 GUI).
schtasks /run /tn "LumaShot" | Out-Null

# Wait for shot.done marker (up to 8s).
$deadline = (Get-Date).AddSeconds(8)
while (-not (Test-Path "$OUT/shot.done") -and (Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 250
}
if (Test-Path "$OUT/shot.done") {
    Get-Content "$OUT/shot.done" | Out-File "$OUT/night_shot_result.txt" -Encoding ascii
} else {
    "shot timeout" | Out-File "$OUT/night_shot_result.txt" -Encoding ascii
}