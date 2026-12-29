$procs = Get-Process lumarust -ErrorAction SilentlyContinue
Write-Output ("lumarust processes: {0}" -f (($procs | ForEach-Object { $_.Id }) -join ','))
$exe = "I:\LumaRust\target\release\lumarust.exe"
Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;
using System.Collections.Generic;
public class VE3 {
  [DllImport("shell32.dll", CharSet=CharSet.Unicode)] static extern uint ExtractIconEx(string libName, int iconIndex, IntPtr[] largeIcons, IntPtr[] smallIcons, uint nImages);
  [DllImport("user32.dll")] static extern bool DestroyIcon(IntPtr h);
  [DllImport("user32.dll")] static extern uint GetIconInfoCount(string exe);
  delegate bool Proc(IntPtr h, IntPtr lp);
  [DllImport("user32.dll")] static extern bool EnumWindows(Proc cb, IntPtr lp);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern int GetWindowLong(IntPtr h, int idx);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  public static string IconCount(string exe) {
    IntPtr[] large = new IntPtr[4];
    uint n = ExtractIconEx(exe, -1, large, null, 4);
    if (n == 0) return "ExtractIconEx: 0 icons (NO icon resource in exe)";
    return string.Format("ExtractIconEx: {0} icon(s) in exe, first hicon={1}", n, (long)large[0]);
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
      res.Add(string.Format("vis={0} ex=0x{1:X} title='{2}' TOOLWIN={3} taskbar={4}", vis, ex, sb.ToString(), tool, vis && (!tool || app)));
      return true;
    }, IntPtr.Zero);
    return res;
  }
}
"@
Write-Output ("=== exe icon: " + [VE3]::IconCount($exe))
foreach ($p in $procs) {
  Write-Output ("=== PID {0} windows ===" -f $p.Id)
  [VE3]::Run([uint32]$p.Id) | ForEach-Object { Write-Output ("  " + $_) }
}
