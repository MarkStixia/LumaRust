# win-dumpwin.ps1 - dump all top-level window titles/visibility in Session 1.
$ErrorActionPreference = "Continue"
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public struct WRECT { public int L,T,R,B; }
public static class DW {
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr c);
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out WRECT r);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string cls, string title);
    public static string Run() {
        var sb = new StringBuilder();
        EnumWindows((h, l) => {
            var t = new StringBuilder(512);
            GetWindowTextW(h, t, 512);
            string title = t.ToString();
            if (title.Length > 0) {
                WRECT r; GetWindowRect(h, out r);
                uint pid; GetWindowThreadProcessId(h, out pid);
                sb.AppendLine(h + " vis=" + IsWindowVisible(h) + " pid=" + pid + " rect=" + r.L+","+r.T+","+r.R+","+r.B + " [" + title + "]");
            }
            return true;
        }, IntPtr.Zero);
        IntPtr f = FindWindowW(null, "LumaRust");
        sb.AppendLine("FINDWINDOW 'LumaRust' = " + f);
        IntPtr f2 = FindWindowW(null, "LumaRust Settings");
        sb.AppendLine("FINDWINDOW 'LumaRust Settings' = " + f2);
        return sb.ToString();
    }
}
"@
[DW]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
[DW]::Run() | Out-File I:/tmp/winlist.txt -Encoding utf8
"dumped" | Out-File I:/tmp/dump.done -Encoding ascii