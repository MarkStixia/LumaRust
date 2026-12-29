# win-enum.ps1 - list all top-level windows whose title contains "Luma".
$ErrorActionPreference = "Stop"
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public class E {
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr l);
    public delegate bool EnumWindowsProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder t, int n);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string cls, string title);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
    public struct R { public int L, T, Rt, B; }
}
"@
[E]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
$sb = New-Object System.Text.StringBuilder 256
[E]::EnumWindows({
    param($h, $l)
    $sb.Clear() | Out-Null
    [E]::GetWindowTextW($h, $sb, 256) | Out-Null
    $t = $sb.ToString()
    if ($t -match 'Luma') {
        $r = New-Object E+R
        [E]::GetWindowRect($h, [ref]$r) | Out-Null
        Write-Output ("HWND=" + $h + " vis=" + [E]::IsWindowVisible($h) + " rect=(" + $r.L + "," + $r.T + "," + $r.Rt + "," + $r.B + ") title=[" + $t + "]")
    }
    return $true
}, [IntPtr]::Zero) | Out-Null

$fw = [E]::FindWindowW($null, "LumaRust")
Write-Output ("FindWindowW('LumaRust') = " + $fw)