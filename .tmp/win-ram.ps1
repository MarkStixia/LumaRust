$ErrorActionPreference = "Continue"
Set-Location I:\LumaRust

Write-Output "=== kill existing lumarust ==="
Get-Process lumarust -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500

Write-Output "=== git pull ==="
git pull 2>&1 | Select-Object -Last 2
git log --oneline -1

Write-Output "=== cargo build --release -p lumarust-ui ==="
cargo build --release -p lumarust-ui 2>&1 | Select-Object -Last 4
$exe = Get-Item I:\LumaRust\target\release\lumarust.exe
Write-Output ("release exe: " + $exe.Length + " bytes, " + $exe.LastWriteTime)

Write-Output "=== relaunch GUI (schtasks LumaRustGUI) ==="
schtasks /run /tn "LumaRustGUI" 2>&1 | Out-String
Start-Sleep -Seconds 8

function Show-Ram($label) {
    $p = Get-Process lumarust -ErrorAction SilentlyContinue
    if (-not $p) { Write-Output ($label + ": lumarust NOT running"); return }
    $mb = [math]::Round($p.WorkingSet64 / 1MB, 1)
    $priv = [math]::Round($p.PrivateMemorySize64 / 1MB, 1)
    Write-Output ($label + ": PID=" + $p.Id + " SessionId=" + $p.SessionId + " WorkingSet=" + $mb + " MB  Private=" + $priv + " MB  Threads=" + $p.Threads.Count + "  Handles=" + $p.HandleCount)
}

Show-Ram "tray-idle (8s)"
Start-Sleep -Seconds 5
Show-Ram "tray-idle (13s)"

Write-Output "=== log tail ==="
$log = "$env:LOCALAPPDATA\LumaRust\lumarust.log"
if (Test-Path $log) { Get-Content $log -Tail 16 }