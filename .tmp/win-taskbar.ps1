Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public class W {
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr lp);
  public delegate bool EnumWindowsProc(IntPtr h, IntPtr lp);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr h, int idx);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern uint GetWindowLongPtr(IntPtr h, int idx);
}
"@
$p = Get-Process lumarust -ErrorAction SilentlyContinue
if (-not $p) { Write-Output "no lumarust"; exit }
$pid_ = $p.Id
# Показать flyout + menu через QA
function Send-QA($cmd) { try { $c=New-Object Net.Sockets.TcpClient("127.0.0.1",47831); $s=$c.GetStream(); $w=New-Object IO.StreamWriter($s); $w.Write($cmd); $w.Flush(); Start-Sleep -Milliseconds 200; $c.Close() } catch {} }
Send-QA "flyout"; Start-Sleep -Milliseconds 600
Send-QA "tray-menu"; Start-Sleep -Milliseconds 600
Write-Output ("lumarust PID={0}, windows:" -f $pid_)
$cb = [W+EnumWindowsProc]{
  param($h, $lp)
  $wp = 0u
  [W]::GetWindowThreadProcessId($h, [ref]$wp) | Out-Null
  if ($wp -eq $pid_) {
    $vis = [W]::IsWindowVisible($h)
    $ex = [W]::GetWindowLong($h, -20)  # GWL_EXSTYLE
    $sb = New-Object System.Text.StringBuilder 256
    [W]::GetWindowText($h, $sb, 256) | Out-Null
    $toolwin = ($ex -band 0x80) -ne 0
    $appwin = ($ex -band 0x400) -ne 0
    $inTaskbar = $vis -and (-not $toolwin -or $appwin)
    Write-Output ("  hwnd={0} vis={1} ex=0x{2:X} title='{3}' TOOLWINDOW={4} APPWINDOW={5} -> taskbar={6}" -f $h.ToInt64(), $vis, $ex, $sb.ToString(), $toolwin, $appwin, $inTaskbar)
  }
  return $true
}
[W]::EnumWindows($cb, [IntPtr]::Zero) | Out-Null
