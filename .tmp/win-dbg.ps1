$ErrorActionPreference = 'Continue'
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"
Set-Location I:\LumaRust
"=== rustup component add llvm-tools-preview ==="
rustup component add llvm-tools-preview 2>&1 | Select-Object -Last 2
"=== cargo build (debug) ==="
cargo build -p lumarust-ui 2>&1 | Select-Object -Last 2
$exe = "I:\LumaRust\target\debug\lumarust.exe"
"=== run debug --list (expect crash) ==="
cmd /c "`"$exe`" --list 1> I:\tmp\dbg-list-out.txt 2> I:\tmp\dbg-list-err.txt"
"exit=$LASTEXITCODE"
"--- stdout ---"; Get-Content I:\tmp\dbg-list-out.txt -ErrorAction SilentlyContinue
"--- stderr ---"; Get-Content I:\tmp\dbg-list-err.txt -ErrorAction SilentlyContinue
"--- last Application Error event ---"
$ev = Get-WinEvent -FilterHashtable @{LogName='Application'; ProviderName='Application Error'} -MaxEvents 5 -ErrorAction SilentlyContinue | Where-Object { $_.Message -match 'lumarust' } | Select-Object -First 1
if ($ev) { ($ev.Message -split "`n" | Select-Object -First 8) -join "`n" }
"=== symbolize ==="
$sym = "$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-msvc\lib\rustlib\x86_64-pc-windows-msvc\bin\llvm-symbolizer.exe"
if (Test-Path $sym) {
  $m = [regex]::Match($ev.Message, '0x([0-9a-fA-F]{6,16})\s*$')
  "offset raw: $($m.Groups[1].Value)"
} else { "llvm-symbolizer not at $sym" }