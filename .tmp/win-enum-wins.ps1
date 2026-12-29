$ErrorActionPreference = "Stop"
Add-Type @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public class WE {
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr hwnd, StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern int GetWindowTextLength(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    public static void Dump(uint pid) {
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p != pid) return true;
            int len = GetWindowTextLength(h);
            StringBuilder sb = new StringBuilder(len + 2);
            GetWindowText(h, sb, len + 2);
            Console.WriteLine("hwnd=" + h + " vis=" + IsWindowVisible(h) + " title=[" + sb + "]");
            return true;
        }, IntPtr.Zero);
    }
}
"@
$lp = (Get-Process lumarust -ErrorAction SilentlyContinue | Select-Object -First 1).Id
Write-Output "lumarust pid=$lp"
[WE]::Dump([uint32]$lp)