$ErrorActionPreference = 'Continue'
$exe = "I:\LumaRust\target\release\lumarust.exe"
Set-Location I:\LumaRust

"=== 1. --ping (no daemon, direct) ==="
& $exe --ping 2>&1
"exit=$LASTEXITCODE"

"`n=== 2. --diagnose ==="
& $exe --diagnose 2>&1
"exit=$LASTEXITCODE"

"`n=== 3. --list (direct) ==="
& $exe --list 2>&1
"exit=$LASTEXITCODE"