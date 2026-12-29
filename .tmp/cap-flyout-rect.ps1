$ErrorActionPreference = "Stop"
Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public struct LRECT { public int L, T, R, B; }
public static class FR2 {
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string cls, string title);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out LRECT r);
    [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr hwnd, int attr, out LRECT r, int size);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr hwnd, int idx);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr hwnd, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
    // Найти HWND по подстроке title в процессе lumarust (любой monitor)
    public static IntPtr FindSub(uint pid, string needle) {
        IntPtr found = IntPtr.Zero;
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p != pid) return true;
            StringBuilder sb = new StringBuilder(256); GetWindowText(h, sb, 256);
            if (sb.ToString().Contains(needle)) { found = h; return false; }
            return true;
        }, IntPtr.Zero);
        return found;
    }
}
"@
[FR2]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
try { $c=New-Object Net.Sockets.TcpClient("127.0.0.1",47831); $s=$c.GetStream(); $w=New-Object IO.StreamWriter($s); $w.Write("flyout"); $w.Flush(); Start-Sleep -Milliseconds 300; $c.Close() } catch {}
Start-Sleep -Milliseconds 1500
$lp = (Get-Process lumarust -ErrorAction SilentlyContinue | Select-Object -First 1).Id
$hwnd = [FR2]::FindSub([uint32]$lp, "LumaRust")
$r = New-Object LRECT
if ($hwnd -ne [IntPtr]::Zero) {
  $hr = [FR2]::DwmGetWindowAttribute($hwnd, 9, [ref]$r, 16)
  if ($hr -ne 0) { [FR2]::GetWindowRect($hwnd, [ref]$r) | Out-Null }
}
$ex = if ($hwnd -ne [IntPtr]::Zero) { [FR2]::GetWindowLong($hwnd, -20) } else { 0 }
$vis = if ($hwnd -ne [IntPtr]::Zero) { [FR2]::IsWindowVisible($hwnd) } else { $false }
"pid=$lp hwnd=$hwnd vis=$vis ex=0x{0:X} rect=({1},{2},{3},{4})" -f $ex,$r.L,$r.T,$r.R,$r.B | Out-File I:/tmp/flyout_rect.txt -Encoding ascii
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
$vs = [System.Windows.Forms.SystemInformation]::VirtualScreen
# Захват: flyout + вся taskbar-полоса под ним (от flyout.L до flyout.R, высота = flyout + 300px вниз до taskbar)
$fx = $r.L; $fy = $r.T
$cw = 900; $ch = ($r.B - $r.T) + 320
if ($fx + $cw -gt $vs.Right) { $cw = $vs.Right - $fx }
$bmp = New-Object System.Drawing.Bitmap $cw, $ch
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($fx, $fy - 10, 0, 0, (New-Object System.Drawing.Size $cw, $ch))
$g.Dispose()
$bmp.Save("I:/tmp/shot_flyout_tb.png", [System.Drawing.Imaging.ImageFormat]::Png)
$bmp.Dispose()
"done hwnd=$hwnd ex=0x{0:X} rect=({1},{2},{3},{4})" -f $ex,$r.L,$r.T,$r.R,$r.B | Out-File I:/tmp/shot.done -Encoding ascii
