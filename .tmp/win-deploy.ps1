$ErrorActionPreference = "Continue"
Set-Location I:\LumaRust

Write-Output "=== kill existing lumarust ==="
Get-Process lumarust -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500

Write-Output "=== git pull ==="
git pull 2>&1 | Select-Object -Last 3
git log --oneline -1

Write-Output "=== cargo build --release -p lumarust-ui ==="
cargo build --release -p lumarust-ui 2>&1 | Select-Object -Last 5
Write-Output ("release exe: " + (Get-Item I:\LumaRust\target\release\lumarust.exe).Length + " bytes, " + (Get-Item I:\LumaRust\target\release\lumarust.exe).LastWriteTime)

Write-Output "=== relaunch GUI in interactive session (schtasks LumaRustGUI) ==="
schtasks /run /tn "LumaRustGUI" 2>&1 | Out-String
Start-Sleep -Seconds 6
$p = Get-Process lumarust -ErrorAction SilentlyContinue
if ($p) {
    $sid = (query session $p.Id 2>$null | Select-Object -Last 1)
    Write-Output ("lumarust PID=" + $p.Id + " SessionId=" + $p.SessionId + " started=" + $p.StartTime)
} else {
    Write-Output "lumarust NOT running"
}

Write-Output "=== log tail ==="
$log = "$env:LOCALAPPDATA\LumaRust\lumarust.log"
if (Test-Path $log) { Get-Content $log -Tail 12 }