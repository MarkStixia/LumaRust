Add-Type -AssemblyName System.Drawing
# 1) Иконка exe встроена?
$exe = "I:\LumaRust\target\release\lumarust.exe"
try {
  $ico = New-Object System.Drawing.Icon($exe, 32, 32)
  Write-Output ("ICON embedded: {0}x{1}" -f $ico.Width, $ico.Height)
  $ico.Dispose()
} catch { Write-Output ("ICON extract failed: {0}" -f $_.Exception.Message) }

# 2) Flyout exstyle сразу после создания (early toolwindow patch)
$p = Get-Process lumarust -ErrorAction SilentlyContinue
if (-not $p) { Write-Output "no lumarust"; exit }
$pid_ = [uint32]$p.Id
Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;
using System.Collections.Generic;
public class VE {
  delegate bool Proc(IntPtr h, IntPtr lp);
  [DllImport("user32.dll")] static extern bool EnumWindows(Proc cb, IntPtr lp);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern int GetWindowLong(IntPtr h, int idx);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h, int cmd);
  public static List<string> Run(uint pid, bool showFlyout) {
    var res = new List<string>();
    EnumWindows((h, lp) => {
      uint wp; GetWindowThreadProcessId(h, out wp);
      if (wp != pid) return true;
      var sb = new StringBuilder(256); GetWindowText(h, sb, 256);
      string title = sb.ToString();
      // Форсируем видимость flyout (title == 'LumaRust', не tray/settings/hotkeys)
      if (showFlyout && title == "LumaRust") ShowWindow(h, 5); // SW_SHOW
      bool vis = IsWindowVisible(h);
      int ex = GetWindowLong(h, -20);
      bool tool = (ex & 0x80) != 0;
      bool app = (ex & 0x400) != 0;
      bool taskbar = vis && (!tool || app);
      res.Add(string.Format("vis={0} ex=0x{1:X} title='{2}' TOOLWIN={3} taskbar={4}", vis, ex, title, tool, taskbar));
      return true;
    }, IntPtr.Zero);
    return res;
  }
}
"@
Write-Output "=== windows (flyout forced visible) ==="
[VE]::Run($pid_, $true) | ForEach-Object { Write-Output ("  " + $_) }
