$p = Get-Process lumarust -ErrorAction SilentlyContinue
if ($p) {
  $ws = [math]::Round($p.WorkingSet64/1MB,1)
  $pr = [math]::Round($p.PrivateMemorySize64/1MB,1)
  Write-Output ("PID={0} WS_MB={1} Private_MB={2} CPU_s={3}" -f $p.Id,$ws,$pr,[math]::Round($p.CPU,1))
} else { Write-Output "no lumarust process" }
