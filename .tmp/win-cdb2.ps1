$ErrorActionPreference = 'Continue'
$cdb = "C:\Program Files\WindowsApps\Microsoft.WinDbg_1.2612.1001.0_x64__8wekyb3d8bbwe\amd64\cdb.exe"
Set-Content -Path I:\tmp\run-lumarust.bat -Value '"I:\LumaRust\target\debug\lumarust.exe" --list'
"=== cdb run ==="
& $cdb -logo I:\tmp\cdb-log.txt -g -G -c ".lasterror; k; q" I:\tmp\run-lumarust.bat 2>&1 | Select-Object -Last 45
"=== cdb-log tail ==="
Get-Content I:\tmp\cdb-log.txt -Tail 40 -ErrorAction SilentlyContinue