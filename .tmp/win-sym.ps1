$ErrorActionPreference = 'Continue'
$tc = "$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-msvc"
$nm = "$tc\lib\rustlib\x86_64-pc-windows-msvc\bin\llvm-nm.exe"
$exe = "I:\LumaRust\target\debug\lumarust.exe"
$target = 0x1e93385

"=== llvm-nm -> symbols.txt ==="
& $nm -C --defined-only $exe > I:\tmp\symbols.txt 2> I:\tmp\nm-err.txt
"nm-exit=$LASTEXITCODE lines=$((Get-Content I:\tmp\symbols.txt).Count)"
if ((Get-Item I:\tmp\nm-err.txt).Length -gt 0) { Get-Content I:\tmp\nm-err.txt | Select-Object -First 5 }

"=== nearest symbol <= $target ==="
$best = $null
Get-Content I:\tmp\symbols.txt | ForEach-Object {
  if ($_ -match '^([0-9a-fA-F]+)\s+[tTwW]\s+(.+)$') {
    $addr = [Convert]::ToUInt64($Matches[1], 16)
    if ($addr -le $target) {
      if ($null -eq $best -or $addr -gt $best.addr) { $best = @{addr=$addr; name=$Matches[2]} }
    }
  }
}
if ($best) {
  "FOUND: 0x{0:x} {1}" -f $best.addr, $best.name
  "delta: +0x{0:x}" -f ($target - $best.addr)
} else { "no symbol found" }

"=== also release offsets for reference ==="
foreach ($t in @(0xb6da66, 0xbc49e5)) {
  $b = $null
  Get-Content I:\tmp\symbols.txt | ForEach-Object {
    if ($_ -match '^([0-9a-fA-F]+)\s+[tTwW]\s+(.+)$') {
      $addr = [Convert]::ToUInt64($Matches[1], 16)
      if ($addr -le $t) { if ($null -eq $b -or $addr -gt $b.addr) { $b = @{addr=$addr; name=$Matches[2]} } }
    }
  }
  if ($b) { "release-ish 0x{0:x} -> {1}" -f $t, $b.name }
}