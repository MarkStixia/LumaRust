$ErrorActionPreference = 'Continue'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location I:\LumaRust
git pull 2>&1 | Out-Null
"HEAD: $(git log --oneline -1)"
cargo build -p lumarust-ui 2>&1 | Select-Object -Last 1
"=== run --list ==="
cmd /c "`"I:\LumaRust\target\debug\lumarust.exe`" --list 1> I:\tmp\list-out.txt 2> I:\tmp\list-err.txt"
"exit=$LASTEXITCODE"
"--- stdout ---"; Get-Content I:\tmp\list-out.txt -ErrorAction SilentlyContinue
"--- stderr ---"; Get-Content I:\tmp\list-err.txt -ErrorAction SilentlyContinue
"=== log tail (wmi steps) ==="
Get-Content "$env:LOCALAPPDATA\LumaRust\lumarust.log" -Tail 25