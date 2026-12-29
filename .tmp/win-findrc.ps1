Stop-Process -Name lumarust -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 500
Write-Output "--- rc.exe search (Windows SDK) ---"
$dirs = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin" -Directory -ErrorAction SilentlyContinue
foreach ($d in $dirs) {
  $rc = Get-ChildItem "$($d.FullName)\x64\rc.exe" -ErrorAction SilentlyContinue
  if ($rc) { Write-Output ("rc.exe: {0}" -f $rc.FullName) }
}
Write-Output "--- windres (Rust toolchain / binutils) ---"
$wr = Get-ChildItem "$env:USERPROFILE\.rustup\toolchains" -Recurse -Filter "windres.exe" -ErrorAction SilentlyContinue | Select-Object -First 2
foreach ($w in $wr) { Write-Output ("windres: {0}" -f $w.FullName) }
$wr2 = Get-Command windres -ErrorAction SilentlyContinue
if ($wr2) { Write-Output ("windres PATH: {0}" -f $wr2.Source) }
Write-Output "--- vswhere / vc vars rc ---"
Get-ChildItem "C:\Program Files\Microsoft Visual Studio" -Recurse -Filter "rc.exe" -ErrorAction SilentlyContinue | Select-Object -First 3 | ForEach-Object { Write-Output ("vs rc: {0}" -f $_.FullName) }
