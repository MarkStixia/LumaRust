$ErrorActionPreference = "Continue"
$p = Get-Process lumarust -ErrorAction SilentlyContinue
if (-not $p) { Write-Output "lumarust NOT running"; exit }
$mb = [math]::Round($p.WorkingSet64 / 1MB, 1)
$priv = [math]::Round($p.PrivateMemorySize64 / 1MB, 1)
Write-Output ("flyout-open: PID=" + $p.Id + " SessionId=" + $p.SessionId + " WorkingSet=" + $mb + " MB  Private=" + $priv + " MB  Threads=" + $p.Threads.Count + "  Handles=" + $p.HandleCount)
Start-Sleep -Seconds 4
$p = Get-Process lumarust -ErrorAction SilentlyContinue
$mb = [math]::Round($p.WorkingSet64 / 1MB, 1)
$priv = [math]::Round($p.PrivateMemorySize64 / 1MB, 1)
Write-Output ("flyout-open (4s): WorkingSet=" + $mb + " MB  Private=" + $priv + " MB")
