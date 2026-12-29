$ErrorActionPreference = 'Continue'
$u = $env:USERPROFILE
"USERPROFILE=$u"
foreach ($p in @("$u\.cargo\bin\cargo.exe", 'C:\Program Files\Rust', 'C:\Rust', "$u\scoop\shims\cargo.exe", "$u\.rustup", "$u\.cargo\registry")) {
  if (Test-Path $p) { "FOUND: $p" }
}
Get-PSDrive -PSProvider FileSystem | ForEach-Object {
  "{0}: free {1:N1} GB" -f $_.Name, ($_.Free/1GB)
}
"--- monitors ---"
Get-CimInstance Win32_videocontroller | Select-Object Name, @{n='Drivers';e={$_.DriverVersion}} | Format-Table -AutoSize | Out-String
"--- existing lumarust ---"
Get-ChildItem -Path C:\, I:\ -Filter 'lumarust*' -Recurse -Depth 2 -ErrorAction SilentlyContinue | Select-Object FullName, Length, LastWriteTime | Format-Table -AutoSize | Out-String