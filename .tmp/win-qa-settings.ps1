param([string]$Target = "settings:1")
$c = New-Object Net.Sockets.TcpClient('127.0.0.1', 47831)
$s = $c.GetStream()
$w = New-Object IO.StreamWriter($s)
$w.Write($Target)
$w.Flush()
Start-Sleep -Milliseconds 3000
$c.Close()
Write-Output ("QA sent: " + $Target)
