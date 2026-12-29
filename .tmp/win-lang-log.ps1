$ErrorActionPreference = "Stop"
$c = New-Object Net.Sockets.TcpClient("127.0.0.1", 47831)
$w = New-Object IO.StreamWriter($c.GetStream())
$w.Write("settings:0")
$w.Flush()
$c.Close()
Start-Sleep -Milliseconds 900
Get-Content "$env:LOCALAPPDATA\LumaRust\lumarust.log" -Tail 50 | Select-String -Pattern "apply_language|GetUserDefaultUILanguage"