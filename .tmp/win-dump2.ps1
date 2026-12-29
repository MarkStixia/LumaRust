$ErrorActionPreference = 'Continue'
"=== WerSvc status ==="
Get-Service WerSvc -ErrorAction SilentlyContinue | Select-Object Name, Status, StartType | Format-Table -AutoSize | Out-String
"=== admin check ==="
whoami /groups | Select-String "S-1-5-32-544" | Select-Object -First 1
"=== enable WerSvc ==="
try { Set-Service WerSvc -StartupType Automatic -ErrorAction Stop; Start-Service WerSvc -ErrorAction Stop; "WerSvc started" } catch { "WerSvc enable failed: $_" }
"=== HKLM LocalDumps ==="
try {
  $k = "HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps\lumarust.exe"
  New-Item -Path $k -Force | Out-Null
  Set-ItemProperty -Path $k -Name DumpType -Value 2
  Set-ItemProperty -Path $k -Name DumpCount -Value 5
  Set-ItemProperty -Path $k -Name DumpFolder -Value "C:\Dumps"
  "HKLM key set"
} catch { "HKLM failed: $_" }
"=== download procdump ==="
Invoke-WebRequest -Uri "https://download.sysinternals.com/files/Procdump.zip" -OutFile I:\tmp\procdump.zip -UseBasicParsing
Expand-Archive -Path I:\tmp\procdump.zip -DestinationPath I:\tmp\procdump -Force
Get-ChildItem I:\tmp\procdump | Select-Object -ExpandProperty Name
"=== run --list under procdump ==="
Set-Content -Path I:\tmp\run-lumarust.bat -Value '"I:\LumaRust\target\debug\lumarust.exe" --list'
& I:\tmp\procdump\procdump64.exe -ma -x C:\Dumps I:\tmp\run-lumarust.bat 2>&1 | Select-Object -Last 15
Start-Sleep -Seconds 2
Get-ChildItem C:\Dumps -Filter '*.dmp' -ErrorAction SilentlyContinue | Select-Object Name, Length | Format-Table -AutoSize | Out-String