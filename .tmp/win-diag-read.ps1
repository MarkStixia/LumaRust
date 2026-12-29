$ErrorActionPreference = "Continue"
$p = "$env:LOCALAPPDATA\LumaRust\diagnose.txt"
Write-Output "=== diagnose.txt ==="
if (Test-Path $p) { Get-Content $p } else { Write-Output "NOT FOUND: $p" }
Write-Output "=== relaunch GUI session1 ==="
schtasks /run /tn "LumaRustGUI" 2>&1 | Select-Object -Last 1
Start-Sleep -Seconds 4
$proc = Get-Process lumarust -ErrorAction SilentlyContinue | Select-Object -First 1
if ($proc) { Write-Output ("lumarust PID={0} SessionId={1}" -f $proc.Id, $proc.SessionId) } else { Write-Output "no lumarust process" }
$log = "$env:LOCALAPPDATA\LumaRust\lumarust.log"
Write-Output "=== log tail (monitors) ==="
Get-Content $log -Tail 25 | Select-String -Pattern "monitor|DDC/CI|overlay|WinDisc|DISPLAY|final|hardware" | Select-Object -Last 18