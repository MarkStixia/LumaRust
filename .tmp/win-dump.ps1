$ErrorActionPreference = 'Continue'
$cdb = "C:\Program Files\WindowsApps\Microsoft.WinDbg_1.2612.1001.0_x64__8wekyb3d8bbwe\amd64\cdb.exe"

"=== configure WER LocalDumps (HKCU) ==="
$key = "HKCU:\SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps\lumarust.exe"
New-Item -Path $key -Force | Out-Null
Set-ItemProperty -Path $key -Name DumpType -Value 2   # 2 = full dump
Set-ItemProperty -Path $key -Name DumpCount -Value 5
Set-ItemProperty -Path $key -Name DumpFolder -Value "C:\Dumps"
New-Item -ItemType Directory -Force -Path C:\Dumps | Out-Null
"key set"

"=== run --list (expect crash -> dump) ==="
cmd /c "I:\LumaRust\target\debug\lumarust.exe --list 1> I:\tmp\l-out.txt 2> I:\tmp\l-err.txt"
"exit=$LASTEXITCODE"
Start-Sleep -Seconds 3
$dumps = Get-ChildItem C:\Dumps -Filter '*.dmp' -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending
$dumps | Select-Object Name, Length, LastWriteTime | Format-Table -AutoSize | Out-String
if (-not $dumps) { "NO DUMPS - WER ne srabotal"; exit }

$dump = $dumps[0].FullName
"=== analyze $dump ==="
& $cdb -z $dump -y "srv*" -c "~* k; q" 2>&1 | Select-Object -Last 80