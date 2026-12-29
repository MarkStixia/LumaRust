$ErrorActionPreference = 'Continue'
$exe = "I:\LumaRust\target\release\lumarust.exe"
$logDir = "$env:LOCALAPPDATA\LumaRust"
"=== log dir ==="
Get-ChildItem $logDir -ErrorAction SilentlyContinue | Select-Object Name, Length, LastWriteTime | Format-Table -AutoSize | Out-String

"=== --list via file redirect ==="
cmd /c "`"$exe`" --list 1> I:\tmp\list-out.txt 2> I:\tmp\list-err.txt"
"exit=$LASTEXITCODE"
"--- stdout ---"; Get-Content I:\tmp\list-out.txt -ErrorAction SilentlyContinue
"--- stderr ---"; Get-Content I:\tmp\list-err.txt -ErrorAction SilentlyContinue

"=== --diagnose via file redirect ==="
cmd /c "`"$exe`" --diagnose 1> I:\tmp\diag-out.txt 2> I:\tmp\diag-err.txt"
"exit=$LASTEXITCODE"
"--- stdout ---"; Get-Content I:\tmp\diag-out.txt -ErrorAction SilentlyContinue
"--- stderr ---"; Get-Content I:\tmp\diag-err.txt -ErrorAction SilentlyContinue
"--- diagnose.txt ---"
Get-Content "$logDir\diagnose.txt" -ErrorAction SilentlyContinue | Select-Object -First 40

"=== tail lumarust.log ==="
Get-Content "$logDir\lumarust.log" -Tail 30 -ErrorAction SilentlyContinue