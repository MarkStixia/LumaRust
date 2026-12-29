Set-Location I:\LumaRust
# Force build.rs rerun
(Get-Item crates\ui\build.rs).LastWriteTime = Get-Date
cargo build --release -p lumarust-ui 2>&1 | Select-String -Pattern 'winresource|ico generation|warning:|Finished|error' | ForEach-Object { $_.Line }
Write-Output "--- rc.exe availability ---"
$rc = Get-Command rc.exe -ErrorAction SilentlyContinue
if ($rc) { Write-Output ("rc.exe: {0}" -f $rc.Source) } else { Write-Output "rc.exe NOT in PATH" }
Write-Output "--- exe icon via PE (Shell\Extends properties) ---"
$shell = New-Object -ComObject Shell.Application
$folder = $shell.Namespace("I:\LumaRust\target\release")
$item = $folder.ParseName("lumarust.exe")
$iconLoc = $folder.GetDetailsOf($item, 2)  # Type? 
Write-Output ("exe property[16] (Comment): {0}" -f $folder.GetDetailsOf($item,16))
