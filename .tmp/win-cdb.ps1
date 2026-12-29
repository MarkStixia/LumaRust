$ErrorActionPreference = 'Continue'
"=== find cdb.exe ==="
$cdb = Get-ChildItem "$env:ProgramFiles\WindowsApps" -Recurse -Filter 'cdb.exe' -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty FullName
if (-not $cdb) {
  $cdb = Get-ChildItem "$env:LOCALAPPDATA\Microsoft\WindowsApps" -Recurse -Filter 'cdb.exe' -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty FullName
}
if (-not $cdb) {
  $cdb = Get-ChildItem 'C:\Program Files' -Recurse -Filter 'cdb.exe' -Depth 4 -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty FullName
}
"CDB: $cdb"
if ($cdb) {
  "=== run under cdb ==="
  & $cdb -logo I:\tmp\cdb-log.txt -g -G -c ".lasterror; k; q" "I:\LumaRust\target\debug\lumarust.exe" -- --list 2>&1 | Select-Object -Last 60
}