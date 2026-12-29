try { $c=New-Object Net.Sockets.TcpClient("127.0.0.1",47831); $s=$c.GetStream(); $w=New-Object IO.StreamWriter($s); $w.Write("settings:0"); $w.Flush(); Start-Sleep -Milliseconds 300; $c.Close(); Write-Output "QA settings:0 sent" } catch { Write-Output "QA fail: $_" }
Set-Content I:/tmp/shot_target.txt 'full' -NoNewline
Remove-Item I:/tmp/shot.done,I:/tmp/shot_full.png -Force -ErrorAction SilentlyContinue
schtasks /run /tn "LumaShot" | Out-Null
for ($i=0; $i -lt 24; $i++) { Start-Sleep -Milliseconds 500; if (Test-Path I:/tmp/shot.done) { break } }
if (Test-Path I:/tmp/shot.done) { Write-Output "SHOT DONE" } else { Write-Output "TIMEOUT" }
# Также exstyle/rect Settings окна
Add-Type @"
using System; using System.Runtime.InteropServices; using System.Text;
public class SE {
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr h, int idx);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L,T,R,B; }
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  public static string Run(uint pid) {
    var sb = new StringBuilder();
    EnumWindows(delegate(IntPtr h, IntPtr l) {
      uint p; GetWindowThreadProcessId(h, out p);
      if (p != pid) return true;
      StringBuilder t = new StringBuilder(256); GetWindowText(h, t, 256);
      string title = t.ToString();
      if (!title.Contains("Настройки") && !title.Contains("Settings")) return true;
      RECT r; GetWindowRect(h, out r);
      int ex = GetWindowLong(h, -20);
      bool vis = IsWindowVisible(h);
      sb.AppendFormat("vis={0} ex=0x{1:X} TOOLWIN={2} taskbar={3} rect=({4},{5},{6},{7}) title='{8}'\n", vis, ex, (ex&0x80)!=0, vis && ((ex&0x80)==0||(ex&0x40000)!=0), r.L,r.T,r.R,r.B, title);
      return true;
    }, IntPtr.Zero);
    return sb.ToString();
  }
}
"@
[SE]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
$lp = (Get-Process lumarust -ErrorAction SilentlyContinue | Select-Object -First 1).Id
Write-Output ("=== Settings window (PID={0}) ===" -f $lp)
Write-Output ([SE]::Run([uint32]$lp))
