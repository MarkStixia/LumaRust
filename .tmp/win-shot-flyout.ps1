$ErrorActionPreference = "Continue"
del I:/tmp/shot.done,I:/tmp/shot_flyout.png,I:/tmp/shot_debug.txt,I:/tmp/shot_flyout.err -ErrorAction SilentlyContinue
& 'I:/LumaRust/target/release/lumarust.exe' --ui-show flyout *> I:/tmp/uishow.out
Write-Output "=== uishow.out ==="
Get-Content I:/tmp/uishow.out -ErrorAction SilentlyContinue
Set-Content I:/tmp/shot_target.txt 'flyout'
schtasks /run /tn "LumaShot" | Out-Null
Start-Sleep -Seconds 9
Write-Output "=== shot.done ==="
Get-Content I:/tmp/shot.done -ErrorAction SilentlyContinue
Write-Output "=== shot_debug ==="
Get-Content I:/tmp/shot_debug.txt -ErrorAction SilentlyContinue
$fi = Get-Item I:/tmp/shot_flyout.png -ErrorAction SilentlyContinue
if ($fi) { Write-Output ("png bytes=" + $fi.Length + " mtime=" + $fi.LastWriteTime) } else { Write-Output "NO PNG" }