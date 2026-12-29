$ErrorActionPreference = 'Continue'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location I:\LumaRust
"=== cargo test --workspace ==="
cargo test --workspace 2>&1 | Select-String -Pattern 'test result|error|warning: unused|running' | Select-Object -Last 20 | Out-String
"=== release build ==="
cargo build --release -p lumarust-ui 2>&1 | Select-Object -Last 2
$exe = Get-Item I:\LumaRust\target\release\lumarust.exe
"release exe: $($exe.Length / 1MB) MB, $($exe.LastWriteTime)"
"=== release --list smoke ==="
cmd /c "I:\LumaRust\target\release\lumarust.exe --list 1> I:\tmp\rel-out.txt 2>&1"
"exit=$LASTEXITCODE"; Get-Content I:\tmp\rel-out.txt -ErrorAction SilentlyContinue