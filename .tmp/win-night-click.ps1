# Триггер QA-цели night-click (синтетический клик по пилюле Ночь) и дамп лога.
$c = New-Object Net.Sockets.TcpClient('127.0.0.1', 47831)
$s = $c.GetStream()
$b = [Text.Encoding]::ASCII.GetBytes('night-click')
$s.Write($b, 0, $b.Length)
$s.Flush()
Start-Sleep -Milliseconds 1500
$c.Close()
Write-Host 'sent night-click'
$log = "$env:LOCALAPPDATA\LumaRust\lumarust.log"
if (Test-Path $log) {
    Get-Content $log -Tail 40
} else {
    Write-Host 'no log file'
}