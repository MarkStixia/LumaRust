Add-Type @"
using System; using System.Runtime.InteropServices; using System.Text;
public class MD {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern IntPtr MonitorFromPoint(POINT p, uint flags);
  [DllImport("user32.dll")] public static extern bool GetMonitorInfo(IntPtr hmon, MONITORINFO mi);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L,T,R,B; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X,Y; }
  [StructLayout(LayoutKind.Sequential)] public struct MONITORINFO { public int cbSize; public RECT rcMonitor; public RECT rcWork; public uint dwFlags; }
  public delegate bool EnumMonProc(IntPtr hmon, IntPtr hdc, RECT r, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumDisplayMonitors(IntPtr hdc, IntPtr clip, EnumMonProc cb, IntPtr l);
  public static string Run(uint pid) {
    var sb = new StringBuilder();
    POINT cur; GetCursorPos(out cur);
    sb.AppendFormat("CURSOR=({0},{1})\n", cur.X, cur.Y);
    sb.AppendLine("=== MONITORS ===");
    EnumDisplayMonitors(IntPtr.Zero, IntPtr.Zero, delegate(IntPtr hmon, IntPtr hdc, RECT r, IntPtr l) {
      MONITORINFO mi = new MONITORINFO(); mi.cbSize = Marshal.SizeOf(typeof(MONITORINFO));
      GetMonitorInfo(hmon, mi);
      sb.AppendFormat("mon rcMon=({0},{1},{2},{3}) rcWork=({4},{5},{6},{7})\n", mi.rcMonitor.L,mi.rcMonitor.T,mi.rcMonitor.R,mi.rcMonitor.B, mi.rcWork.L,mi.rcWork.T,mi.rcWork.R,mi.rcWork.B);
      return true;
    }, IntPtr.Zero);
    sb.AppendLine("=== LUMARUST WINDOWS ===");
    EnumWindows2(pid, sb);
    return sb.ToString();
  }
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  public static void EnumWindows2(uint pid, StringBuilder sb) {
    EnumWindows(delegate(IntPtr h, IntPtr l) {
      uint p; GetWindowThreadProcessId(h, out p);
      if (p != pid) return true;
      StringBuilder t = new StringBuilder(256); GetWindowText(h, t, 256);
      string title = t.ToString();
      if (title.Length == 0) return true;
      RECT r; GetWindowRect(h, out r);
      sb.AppendFormat("win '{0}' rect=({1},{2},{3},{4}) w={5} h={6}\n", title, r.L,r.T,r.R,r.B, r.R-r.L, r.B-r.T);
      return true;
    }, IntPtr.Zero);
  }
}
"@
[MD]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
$lp = (Get-Process lumarust -ErrorAction SilentlyContinue | Select-Object -First 1).Id
Write-Output ("PID={0}" -f $lp)
Write-Output ([MD]::Run([uint32]$lp))
# (output уже напечатан выше через Write-Output; дублируем в файл для capture)
