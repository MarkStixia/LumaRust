$p = Get-Process lumarust -ErrorAction SilentlyContinue
if (-not $p) { Start-Process "I:\LumaRust\target\release\lumarust.exe" -WindowStyle Hidden; Start-Sleep 3; $p = Get-Process lumarust }
$pid_ = [uint32]$p.Id
$exe = "I:\LumaRust\target\release\lumarust.exe"
Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;
using System.Collections.Generic;
using System.Drawing;
public class VE2 {
  delegate bool Proc(IntPtr h, IntPtr lp);
  [DllImport("user32.dll")] static extern bool EnumWindows(Proc cb, IntPtr lp);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern int GetWindowLong(IntPtr h, int idx);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern IntPtr LoadImage(IntPtr hinst, string name, int type, int cx, int cy, uint flags);
  [DllImport("user32.dll")] static extern bool GetIconInfo(IntPtr hicon, out ICONINFO ii);
  [StructLayout(LayoutKind.Sequential)] public struct ICONINFO { public bool fIcon; public int xHotspot, yHotspot; public IntPtr hbmMask, hbmColor; }
  public static string IconInfo(string exe) {
    // LoadImage с .exe + IMAGE_ICON грузит главную иконку ресурсаexe
    IntPtr h = LoadImage(IntPtr.Zero, exe, 1, 32, 32, 0x00000040); // LR_LOADFROMFILE? no, 1=IMAGE_ICON
    if (h == IntPtr.Zero) return "LoadImage returned NULL (no icon resource?)";
    ICONINFO ii; GetIconInfo(h, out ii);
    return string.Format("icon loaded OK, hicon={0} hasColor={1}", (long)h, ii.hbmColor != IntPtr.Zero);
  }
  public static List<string> Run(uint pid) {
    var res = new List<string>();
    EnumWindows((h, lp) => {
      uint wp; GetWindowThreadProcessId(h, out wp);
      if (wp != pid) return true;
      var sb = new StringBuilder(256); GetWindowText(h, sb, 256);
      bool vis = IsWindowVisible(h);
      int ex = GetWindowLong(h, -20);
      bool tool = (ex & 0x80) != 0;
      bool app = (ex & 0x400) != 0;
      bool taskbar = vis && (!tool || app);
      res.Add(string.Format("vis={0} ex=0x{1:X} title='{2}' TOOLWIN={3} taskbar={4}", vis, ex, sb.ToString(), tool, taskbar));
      return true;
    }, IntPtr.Zero);
    return res;
  }
}
"@
Write-Output ("=== exe icon (PID={0}) ===" -f $pid_)
Write-Output ([VE2]::IconInfo($exe))
Write-Output "=== windows ==="
[VE2]::Run($pid_) | ForEach-Object { Write-Output ("  " + $_) }
