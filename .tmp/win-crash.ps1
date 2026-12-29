$p = Get-Process lumarust -ErrorAction SilentlyContinue
if ($p) { Write-Output ("RUNNING PID={0} start={1}" -f $p.Id, $p.StartTime) } else { Write-Output "NOT RUNNING (crashed/exited)" }
$log = "$env:LOCALAPPDATA\LumaRust\lumarust.log"
Write-Output "--- panic/error/crash lines (last 20) ---"
Select-String -Path $log -Pattern 'panic|PANIC|WARN|ERROR|crash|violation|0xC0000|abort' -ErrorAction SilentlyContinue |
  Select-Object -Last 20 | ForEach-Object { $_.Line }
Write-Output "--- WER crash dumps (recent) ---"
$wer = "$env:LOCALAPPDATA\Microsoft\Windows\WER\ReportArchive"
Get-ChildItem $wer -Directory -ErrorAction SilentlyContinue | Where-Object { $_.Name -like '*lumarust*' } |
  Select-Object -Last 5 | ForEach-Object { $_.Name }
