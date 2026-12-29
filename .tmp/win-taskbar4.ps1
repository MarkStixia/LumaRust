$p = Get-Process lumarust -ErrorAction SilentlyContinue
if (-not $p) { Write-Output "no lumarust - starting"; Start-Process "I:\LumaRust\target\release\lumarust.exe" -WindowStyle Hidden; Start-Sleep 3; $p = Get-Process lumarust }
$pid_ = [uint32]$p.Id
Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;
using System.Collections.Generic;
public class WinEnum4 {
  delegate bool Proc(IntPtr h, IntPtr lp);
  [DllImport("user32.dll")] static extern bool EnumWindows(Proc cb, IntPtr lp);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern int GetWindowLong(IntPtr h, int idx);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  public static List<string> Run(uint pid) {
    var res = new List<string>();
    EnumWindows((h, lp) => {
      uint wp; GetWindowThreadProcessId(h, out wp);
      if (wp != pid) return true;
      bool vis = IsWindowVisible(h);
      int ex = GetWindowLong(h, -20);
      var sb = new StringBuilder(256); GetWindowText(h, sb, 256);
      bool tool = (ex & 0x80) != 0;
      bool app = (ex & 0x400) != 0;
      bool taskbar = vis && (!tool || app);
      res.Add(string.Format("vis={0} ex=0x{1:X} title='{2}' TOOLWIN={3} APPWIN={4} taskbar={5}", vis, ex, sb.ToString(), tool, app, taskbar));
      return true;
    }, IntPtr.Zero);
    return res;
  }
}
"@
function Send-QA($cmd) { try { $c=New-Object Net.Sockets.TcpClient("127.0.0.1",47831); $s=$c.GetStream(); $w=New-Object IO.StreamWriter($s); $w.Write($cmd); $w.Flush(); Start-Sleep -Milliseconds 200; $c.Close() } catch {} }
# Показать flyout (pin) и сразу перечислить пока видим
Send-QA "flyout"
Start-Sleep -Milliseconds 350
Write-Output "=== after flyout show ==="
[WinEnum4]::Run($pid_) | Where-Object { $_ -like "vis=True*" } | ForEach-Object { Write-Output ("  " + $_) }
Send-QA "tray-menu"
Start-Sleep -Milliseconds 350
Write-Output "=== after tray-menu show ==="
[WinEnum4]::Run($pid_) | Where-Object { $_ -like "vis=True*" } | ForEach-Object { Write-Output ("  " + $_) }
