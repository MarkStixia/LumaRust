$ErrorActionPreference = 'Continue'
$tc = "$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-msvc"
"=== search symbolizer ==="
Get-ChildItem -Path $tc -Recurse -Filter '*symbolizer*' -ErrorAction SilentlyContinue | Select-Object -ExpandProperty FullName
"=== toolchain bin dir ==="
Get-ChildItem "$tc\lib\rustlib\x86_64-pc-windows-msvc\bin" -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Name
"=== rustup bin dir ==="
Get-ChildItem "$tc\bin" -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Name