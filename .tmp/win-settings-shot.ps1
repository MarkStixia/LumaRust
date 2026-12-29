# Open Settings via QA TCP target, screenshot it.
$ErrorActionPreference = "Stop"
$OUT = "I:/tmp"
$tab = "0"
if ($args.Count -gt 0 -and $args[0]) { $tab = $args[0].Trim() }

Remove-Item "$OUT/shot.done","$OUT/shot_debug.txt","$OUT/shot_settings.png","$OUT/shot_settings.err" -ErrorAction SilentlyContinue

$c = New-Object Net.Sockets.TcpClient("127.0.0.1", 47831)
$s = $c.GetStream()
$w = New-Object IO.StreamWriter($s)
$w.Write("settings:$tab")
$w.Flush()
$c.Close()

Start-Sleep -Milliseconds 1200
Set-Content "$OUT/shot_target.txt" "settings" -Encoding ascii
schtasks /run /tn "LumaShot" | Out-Null

$deadline = (Get-Date).AddSeconds(8)
while (-not (Test-Path "$OUT/shot.done") -and (Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 250
}
if (Test-Path "$OUT/shot.done") { Get-Content "$OUT/shot.done" | Out-File "$OUT/settings_shot_result.txt" -Encoding ascii }
else { "shot timeout" | Out-File "$OUT/settings_shot_result.txt" -Encoding ascii }