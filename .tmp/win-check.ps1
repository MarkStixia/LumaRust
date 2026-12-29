Start-Sleep -Seconds 6
$p = Get-Process lumarust -ErrorAction SilentlyContinue
if ($p) {
    Write-Output ("alive PID=" + $p.Id + " SessionId=" + $p.SessionId + " WS='" + $p.MainWindowTitle + "'")
} else {
    Write-Output "DEAD"
}
Get-Content "$env:LOCALAPPDATA\LumaRust\lumarust.log" -Tail 4