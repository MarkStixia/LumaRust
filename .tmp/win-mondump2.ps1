Add-Type @"
using System; using System.Runtime.InteropServices; using System.Text;
public class MD2 {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L,T,R,B; }
  [StructLayout(LayoutKind.Sequential)] public struct MONITORINFO { public int cbSize; public RECT rcMonitor; public RECT rcWork; public uint dwFlags; }
  public delegate bool EnumMonProc(IntPtr hmon, IntPtr hdc, RECT r, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumDisplayMonitors(IntPtr hdc, IntPtr clip, EnumMonProc cb, IntPtr l);
  [DllImport("user32.dll")] public static extern bool GetMonitorInfo(IntPtr hmon, MONITORINFO mi);
  public static string Run() {
    var sb = new StringBuilder();
    int i = 0;
    EnumDisplayMonitors(IntPtr.Zero, IntPtr.Zero, delegate(IntPtr hmon, IntPtr hdc, RECT r, IntPtr l) {
      MONITORINFO mi = new MONITORINFO(); mi.cbSize = Marshal.SizeOf(typeof(MONITORINFO));
      bool ok = GetMonitorInfo(hmon, mi);
      sb.AppendFormat("[{0}] cbParam=({1},{2},{3},{4}) GetMonInfo={5} rcMon=({6},{7},{8},{9}) rcWork=({10},{11},{12},{13}) cbSize={14}\n",
        i, r.L,r.T,r.R,r.B, ok, mi.rcMonitor.L,mi.rcMonitor.T,mi.rcMonitor.R,mi.rcMonitor.B, mi.rcWork.L,mi.rcWork.T,mi.rcWork.R,mi.rcWork.B, mi.cbSize);
      i++;
      return true;
    }, IntPtr.Zero);
    return sb.ToString();
  }
}
"@
[MD2]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
Write-Output ([MD2]::Run())
