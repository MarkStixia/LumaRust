$ErrorActionPreference = 'Continue'
"=== create task (no quotes needed - path has no spaces) ==="
schtasks /create /tn "LumaRustGUI" /tr "I:\LumaRust\target\release\lumarust.exe" /sc ONCE /st 00:00 /F 2>&1 | Out-String
"=== run ==="
schtasks /run /tn "LumaRustGUI" 2>&1 | Out-String
Start-Sleep -Seconds 5
"=== process check ==="
$p = Get-Process lumarust -ErrorAction SilentlyContinue
if ($p) {
  "RUNNING PID=" + $p.Id + " SessionId=" + $p.SessionId
} else {
  "NOT RUNNING"
}
"=== task status ==="
schtasks /query /tn "LumaRustGUI" /fo LIST 2>&1 | Select-String -Pattern 'Status|Last Run|Last Result|Run As|Logon Mode|Mode' | Out-String
"=== log tail ==="
Get-Content "$env:LOCALAPPDATA\LumaRust\lumarust.log" -Tail 6