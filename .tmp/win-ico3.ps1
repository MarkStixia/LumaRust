Stop-Process -Name lumarust -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 800
Set-Location I:\LumaRust
git pull -q 2>&1 | Out-Null
(Get-Item crates\ui\build.rs).LastWriteTime = Get-Date
Write-Output "--- rebuild (winresource) ---"
cargo build --release -p lumarust-ui 2>&1 | Select-String -Pattern 'winresource|ico generation|warning:|Finished|error\[' | ForEach-Object { $_.Line }
