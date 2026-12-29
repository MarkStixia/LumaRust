$ErrorActionPreference = 'Continue'
"=== Windows Kits ==="
Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\Include' -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Name
"=== search wbemprot.h anywhere ==="
$found = Get-ChildItem 'C:\Program Files (x86)\Windows Kits' -Recurse -Filter 'wbemprot.h' -ErrorAction SilentlyContinue | Select-Object -First 3
$found | Select-Object -ExpandProperty FullName
if (-not $found) {
  "=== fallback: search um dir for wbem ==="
  Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\Include' -Recurse -Filter 'wbem*.h' -ErrorAction SilentlyContinue | Select-Object -First 10 -ExpandProperty FullName
}