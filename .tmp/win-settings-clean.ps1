# Minimize Windows Terminal + any non-LumaRust visible titled windows, then show Settings and shoot.
$ErrorActionPreference = "Stop"
$OUT = "I:/tmp"
$tab = "0"
if ($args.Count -gt 0 -and $args[0]) { $tab = $args[0].Trim() }

Add-Type @"
using System;
using System.Runtime.InteropServices;
public class W {
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern int GetWindowTextLength(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, System.Text.StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, System.Text.StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
}
"@

# Minimize every visible top-level window that is not a LumaRust window.
$cb = [W+EnumProc]{
  param($h, $l)
  if (-not [W]::IsWindowVisible($h)) { return $true }
  $t = New-Object System.Text.StringBuilder 512
  [W]::GetWindowText($h, $t, 512) | Out-Null
  $title = $t.ToString()
  $cls = New-Object System.Text.StringBuilder 512
  [W]::GetClassName($h, $cls, 512) | Out-Null
  $cname = $cls.ToString()
  if ($title -like "*LumaRust*") { return $true }
  # Skip shell/taskbar/unknown
  if ($cname -eq "Shell_TrayWnd" -or $cname -eq "Program Manager" -or $title -eq "") { return $true }
  [W]::ShowWindow($h, 6) | Out-Null  # SW_MINIMIZE
  return $true
}
[W]::EnumWindows($cb, [IntPtr]::Zero) | Out-Null

Start-Sleep -Milliseconds 400

# Trigger Settings via QA TCP.
$c = New-Object Net.Sockets.TcpClient("127.0.0.1", 47831)
$s = $c.GetStream()
$w = New-Object IO.StreamWriter($s)
$w.Write("settings:$tab")
$w.Flush()
$c.Close()

Start-Sleep -Milliseconds 1200
Set-Content "$OUT/shot_target.txt" "settings" -Encoding ascii
Remove-Item "$OUT/shot.done","$OUT/shot_debug.txt","$OUT/shot_settings.png","$OUT/shot_settings.err" -ErrorAction SilentlyContinue
schtasks /run /tn "LumaShot" | Out-Null

$deadline = (Get-Date).AddSeconds(8)
while (-not (Test-Path "$OUT/shot.done") -and (Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 250
}
if (Test-Path "$OUT/shot.done") { Get-Content "$OUT/shot.done" | Out-File "$OUT/settings_shot_result.txt" -Encoding ascii }
else { "shot timeout" | Out-File "$OUT/settings_shot_result.txt" -Encoding ascii }