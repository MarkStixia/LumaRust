$ErrorActionPreference = 'Continue'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location I:\LumaRust
"=== cargo --version ==="
cargo --version
"=== cargo test --workspace ==="
cargo test --workspace 2>&1 | ForEach-Object { $_ }
"test-exit=$LASTEXITCODE"