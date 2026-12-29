Stop-Process -Name lumarust -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 800
Set-Location I:\LumaRust
git pull -q 2>&1 | Out-Null
cargo clean -p lumarust-ui 2>&1 | Out-Null
Write-Output "=== clean rebuild, full build.rs output ==="
cargo build --release -p lumarust-ui 2>&1 | Select-String -Pattern 'winresource|ico generation|warning|error|Finished|Compiling lumarust-ui' | ForEach-Object { $_.Line }
Write-Output "=== .ico/.res artifacts ==="
Get-ChildItem I:\LumaRust\target\release\build -Recurse -Include "*.ico","*.res" -ErrorAction SilentlyContinue | ForEach-Object { Write-Output ("{0} ({1} bytes)" -f $_.Name, $_.Length) }
