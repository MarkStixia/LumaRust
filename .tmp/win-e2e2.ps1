$ErrorActionPreference = 'Continue'
$exe = "I:\LumaRust\target\release\lumarust.exe"
"exe exists: $(Test-Path $exe)"

"=== cmd /c --ping ==="
cmd /c "`"$exe`" --ping > I:\tmp\out-ping.txt 2>&1"
"cmd-exit=$LASTEXITCODE"
"--- out-ping.txt ---"
Get-Content I:\tmp\out-ping.txt -ErrorAction SilentlyContinue

"=== Start-Process --ping (redirect) ==="
$p = Start-Process -FilePath $exe -ArgumentList '--ping' -NoNewWindow -Wait -PassThru -RedirectStandardOutput I:\tmp\out-ping2.txt -RedirectStandardError I:\tmp\out-ping2err.txt
"exitcode=$($p.ExitCode)"
"--- stdout ---"; Get-Content I:\tmp\out-ping2.txt -ErrorAction SilentlyContinue
"--- stderr ---"; Get-Content I:\tmp\out-ping2err.txt -ErrorAction SilentlyContinue

"=== processes named lumarust ==="
Get-Process lumarust -ErrorAction SilentlyContinue | Select-Object Id, StartTime, Responding | Format-Table -AutoSize | Out-String