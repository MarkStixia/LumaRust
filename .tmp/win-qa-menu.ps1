# Запуск приложения
$exe = "I:\LumaRust\target\release\lumarust.exe"
Start-Process $exe -WindowStyle Hidden
Start-Sleep -Seconds 3
$p = Get-Process lumarust -ErrorAction SilentlyContinue
if (-not $p) { Write-Output "APP NOT RUNNING after start"; exit }
Write-Output ("started PID={0}" -f $p.Id)

function Send-QA($cmd) {
  try {
    $c = New-Object Net.Sockets.TcpClient("127.0.0.1", 47831)
    $s = $c.GetStream()
    $w = New-Object IO.StreamWriter($s)
    $w.Write($cmd); $w.Flush()
    Start-Sleep -Milliseconds 200
    $c.Close()
  } catch { Write-Output ("QA send failed: {0}" -f $_.Exception.Message) }
}

# Цикл: показать меню -> скрыть (потеря фокуса) -> показать, 4 раза (репро краш-рекурсии)
for ($i=1; $i -le 4; $i++) {
  Send-QA "tray-menu"
  Start-Sleep -Milliseconds 700
  # клик по flyout чтобы снять фокус с меню (скрытие меню)
  Send-QA "flyout"
  Start-Sleep -Milliseconds 500
  $alive = Get-Process lumarust -ErrorAction SilentlyContinue
  Write-Output ("cycle {0}: alive={1}" -f $i, [bool]$alive)
  if (-not $alive) { Write-Output "CRASHED at cycle $i"; exit }
}
Write-Output "ALL CYCLES OK - no crash"
