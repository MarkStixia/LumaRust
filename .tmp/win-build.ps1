$ErrorActionPreference = 'Continue'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location I:\LumaRust
"=== cargo build --release -p lumarust-ui ==="
cargo build --release -p lumarust-ui 2>&1 | ForEach-Object { $_ }
"build-exit=$LASTEXITCODE"
$exe = "I:\LumaRust\target\release\lumarust.exe"
if (Test-Path $exe) {
  $f = Get-Item $exe
  "EXE: $($f.FullName) size=$([math]::Round($f.Length/1MB,1))MB mtime=$($f.LastWriteTime)"
} else { "EXE MISSING" }