$ErrorActionPreference = "Continue"
Write-Output "=== kill running lumarust ==="
Get-Process lumarust -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Seconds 1
Write-Output "=== git pull ==="
Set-Location I:\LumaRust
git pull 2>&1 | Select-Object -Last 3
Write-Output "=== release build ==="
cargo build --release -p lumarust-ui 2>&1 | Select-Object -Last 3
$exe = "I:\LumaRust\target\release\lumarust.exe"
$fi = Get-Item $exe
Write-Output ("release exe: {0} bytes, {1}" -f $fi.Length, $fi.LastWriteTime)
Write-Output "=== --list ==="
& $exe --list 2>&1 | Select-Object -Last 20
Write-Output "=== --diagnose ==="
& $exe --diagnose 2>&1 | Select-Object -Last 40