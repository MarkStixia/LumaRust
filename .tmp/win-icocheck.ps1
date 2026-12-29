Set-Location I:\LumaRust
Write-Output "--- rebuild (capture winresource/ico warnings) ---"
cargo build --release -p lumarust-ui 2>&1 | Select-String -Pattern 'winresource|ico|warning|rc.exe|Finished' | ForEach-Object { $_.Line }
Write-Output "--- exe icon resource check ---"
$exe = "I:\LumaRust\target\release\lumarust.exe"
if (Test-Path $exe) {
  $fi = Get-Item $exe
  Write-Output ("exe size={0:N0} bytes, mtime={1}" -f $fi.Length, $fi.LastWriteTime)
  # Check if exe has a version info / icon via .NET
  $asm = [System.Reflection.AssemblyName]::GetAssemblyName($exe)
  Write-Output ("assembly name: {0}" -f $asm.Name)
}
