$ErrorActionPreference = 'Continue'
"=== create scheduled task (runs as logged-on user, interactive session) ==="
schtasks /create /tn "LumaRustGUI" /tr "\"I:\LumaRust\target\release\lumarust.exe\"" /sc ONCE /st 00:00 /F 2>&1 | Out-String
"=== run it ==="
schtasks /run /tn "LumaRustGUI" 2>&1 | Out-String
Start-Sleep -Seconds 4
"=== process check ==="
$p = Get-Process lumarust -ErrorAction SilentlyContinue
if ($p) {
  "RUNNING PID=" + $p.Id + " SessionId=" + $p.SessionId
  $p | ForEach-Object { "MainWindowHandle=" + $_.MainWindowHandle }
} else {
  "NOT RUNNING"
}
"=== task info ==="
schtasks /query /tn "LumaRustGUI" /fo LIST 2>&1 | Select-String -Pattern 'Status|Last Run|Last Result|Mode|Logon Mode|Run As' | Out-String
"=== log tail ==="
Get-Content "$env:LOCALAPPDATA\LumaRust\lumarust.log" -Tail 8