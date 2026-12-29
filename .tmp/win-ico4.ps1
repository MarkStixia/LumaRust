Stop-Process -Name lumarust -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 800
Set-Location I:\LumaRust
git pull -q 2>&1 | Out-Null
# Force build.rs + write_ico rerun
(Get-Item crates\ui\build.rs).LastWriteTime = Get-Date
Remove-Item Env:\CARGO_INVALIDATE -ErrorAction SilentlyContinue
Write-Output "=== FULL build output (winresource/ico/link) ==="
cargo build --release -p lumarust-ui 2>&1 | Select-String -Pattern 'winresource|ico|warning|error|Finished|link-arg|\.res|rc.exe' | ForEach-Object { $_.Line }
Write-Output "=== check .res in target ==="
Get-ChildItem I:\LumaRust\target\release\build\lumarust-ui-* -Recurse -Filter "*.res" -ErrorAction SilentlyContinue | Select-Object -First 3 | ForEach-Object { Write-Output ("res: {0} ({1} bytes)" -f $_.FullName, $_.Length) }
Get-ChildItem I:\LumaRust\target\release\build\lumarust-ui-* -Recurse -Filter "*.ico" -ErrorAction SilentlyContinue | Select-Object -First 3 | ForEach-Object { Write-Output ("ico: {0} ({1} bytes)" -f $_.FullName, $_.Length) }
