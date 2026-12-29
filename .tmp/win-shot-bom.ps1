# win-shot.ps1 - targeted 1:1 screenshots of LumaRust windows for visual QA.
# Runs in interactive Session 1 (task LumaShot). Per-Monitor DPI v2 so window
# coords match physical pixels. CopyFromScreen captures the real DWM composite
# (Win11 rounded corners, frames, tray icon, right-click menu).
#
# Target selection: CLI arg > I:/tmp/shot_target.txt > default "flyout".
#   flyout    -> HWND "LumaRust", DWM extended frame bounds +24px  -> shot_flyout.png
#   settings  -> HWND "LumaRust Settings", GetWindowRect +24px     -> shot_settings.png
#   tray      -> primary monitor bottom-right 460x260              -> shot_tray.png
# Writes marker I:/tmp/shot.done when the PNG is fully flushed.

$ErrorActionPreference = "Stop"
$OUT = "I:/tmp"

Add-Type @"
using System;
using System.Runtime.InteropServices;
[StructLayout(LayoutKind.Sequential)]
public struct LRECT { public int L, T, R, B; }
public static class WS {
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string cls, string title);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out LRECT r);
    [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr hwnd, int attr, out LRECT r, int size);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hwnd, int cmd);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr hwnd, System.Text.StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr hwnd, System.Text.StringBuilder s, int n);
    [DllImport("user32.dll")] public static extern int GetWindowTextLength(IntPtr hwnd);
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
    // Явный C# null (не PowerShell $null) — иначе FindWindowW("", title) не найдёт окно.
    public static IntPtr FindByTitle(string title) { return FindWindowW(null, title); }
    // Поиск окна заданного процесса по подстроке в заголовке (локализованные titles).
    public static IntPtr FindByTitleSub(uint pid, string[] needles) {
        IntPtr found = IntPtr.Zero;
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p != pid || !IsWindowVisible(h)) return true;
            int len = GetWindowTextLength(h);
            if (len <= 0) return true;
            System.Text.StringBuilder sb = new System.Text.StringBuilder(len + 1);
            GetWindowText(h, sb, len + 1);
            string t = sb.ToString();
            foreach (string n in needles) { if (t.Contains(n)) { found = h; return false; } }
            return true;
        }, IntPtr.Zero);
        return found;
    }
    // Минимизировать все видимые top-level окна кроме LumaRust (Terminal/PowerShell и пр.),
    // чтобы они не перекрывали снимок. SW_MINIMIZE = 2.
    public static int MinimizeOthers() {
        int n = 0;
        EnumWindows(delegate(IntPtr h, IntPtr l) {
            if (!IsWindowVisible(h)) return true;
            int len = GetWindowTextLength(h);
            System.Text.StringBuilder sb = new System.Text.StringBuilder(len + 2);
            GetWindowText(h, sb, len + 2);
            string t = sb.ToString();
            if (t.Contains("LumaRust")) return true;
            System.Text.StringBuilder cls = new System.Text.StringBuilder(256);
            GetClassName(h, cls, 256);
            string c = cls.ToString();
            // Пропускаем панель задач/рабочий стол.
            if (c == "Shell_TrayWnd" || c == "Progman" || c == "WorkerW") return true;
            if (len <= 0 && c != "CaskewWindow") return true;
            ShowWindow(h, 2);
            n++;
            return true;
        }, IntPtr.Zero);
        return n;
    }
}
"@

# Per-Monitor DPI Aware V2 (-4): coords become physical pixels.
[WS]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null

# Минимизировать чужие окна (Terminal/PowerShell), чтобы не перекрывали снимок.
[WS]::MinimizeOthers() | Out-Null
Start-Sleep -Milliseconds 400

Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms

# Resolve target.
$target = "flyout"
if ($args.Count -gt 0 -and $args[0]) { $target = $args[0].Trim() }
elseif (Test-Path "$OUT/shot_target.txt") { $target = (Get-Content "$OUT/shot_target.txt" -Raw).Trim() }

$vs = [System.Windows.Forms.SystemInformation]::VirtualScreen

function Save-Crop([int]$sx, [int]$sy, [int]$sw, [int]$sh, [string]$file) {
    if ($sw -lt 1) { $sw = 1 }
    if ($sh -lt 1) { $sh = 1 }
    $bmp = New-Object System.Drawing.Bitmap $sw, $sh
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($sx, $sy, 0, 0, (New-Object System.Drawing.Size $sw, $sh))
    $g.Dispose()
    $bmp.Save($file, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
}

function Get-HwndBounds([string]$title, [bool]$useDwm) {
    $hwnd = [WS]::FindByTitle($title)
    if ($hwnd -eq [IntPtr]::Zero) { return $null }
    $r = New-Object LRECT
    if ($useDwm) {
        $hr = [WS]::DwmGetWindowAttribute($hwnd, 9, [ref]$r, 16)  # DWMWA_EXTENDED_FRAME_BOUNDS
        if ($hr -ne 0) { [WS]::GetWindowRect($hwnd, [ref]$r) | Out-Null }
    } else {
        [WS]::GetWindowRect($hwnd, [ref]$r) | Out-Null
    }
    return $r
}

function Clamp-Expand($r, [int]$pad) {
    $l = $r.L - $pad; $t = $r.T - $pad; $rr = $r.R + $pad; $b = $r.B + $pad
    if ($l -lt $vs.Left) { $l = $vs.Left }
    if ($t -lt $vs.Top) { $t = $vs.Top }
    if ($rr -gt $vs.Right) { $rr = $vs.Right }
    if ($b -gt $vs.Bottom) { $b = $vs.Bottom }
    return @($l, $t, ($rr - $l), ($b - $t))
}

switch ($target) {
    "flyout" {
        $hwnd = [WS]::FindByTitle("LumaRust")
        $sess = (Get-Process -Id $PID).SessionId
        "session=$sess pid=$PID hwnd=$hwnd vis=" + [WS]::IsWindowVisible($hwnd) | Out-File "$OUT/shot_debug.txt" -Encoding ascii
        if ($hwnd -ne [IntPtr]::Zero) {
            $r = New-Object LRECT
            $hr = [WS]::DwmGetWindowAttribute($hwnd, 9, [ref]$r, 16)
            if ($hr -ne 0) { [WS]::GetWindowRect($hwnd, [ref]$r) | Out-Null }
            $c = Clamp-Expand $r 24
            Save-Crop $c[0] $c[1] $c[2] $c[3] "$OUT/shot_flyout.png"
        } else {
            "HWND 'LumaRust' not found" | Out-File "$OUT/shot_flyout.err" -Encoding ascii
        }
    }
    "settings" {
        $lp = (Get-Process lumarust -ErrorAction SilentlyContinue | Select-Object -First 1).Id
        $hwnd = [WS]::FindByTitleSub([uint32]$lp, @("Настройки", "Settings"))
        "settings hwnd=$hwnd vis=" + [WS]::IsWindowVisible($hwnd) | Out-File "$OUT/shot_debug.txt" -Encoding ascii
        if ($hwnd -ne [IntPtr]::Zero) {
            $r = New-Object LRECT
            [WS]::GetWindowRect($hwnd, [ref]$r) | Out-Null
            $c = Clamp-Expand $r 24
            Save-Crop $c[0] $c[1] $c[2] $c[3] "$OUT/shot_settings.png"
        } else {
            "HWND 'LumaRust Settings' not found" | Out-File "$OUT/shot_settings.err" -Encoding ascii
        }
    }
    "menu" {
        $lp = (Get-Process lumarust -ErrorAction SilentlyContinue | Select-Object -First 1).Id
        $hwnd = [WS]::FindByTitleSub([uint32]$lp, @("Меню", "Menu"))
        "menu hwnd=$hwnd vis=" + [WS]::IsWindowVisible($hwnd) | Out-File "$OUT/shot_debug.txt" -Encoding ascii
        if ($hwnd -ne [IntPtr]::Zero) {
            $r = New-Object LRECT
            [WS]::GetWindowRect($hwnd, [ref]$r) | Out-Null
            $c = Clamp-Expand $r 24
            Save-Crop $c[0] $c[1] $c[2] $c[3] "$OUT/shot_menu.png"
        } else {
            "HWND 'LumaRust Menu' not found" | Out-File "$OUT/shot_menu.err" -Encoding ascii
        }
    }
    "tray" {
        $pb = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
        $sx = $pb.Right - 460; $sy = $pb.Bottom - 260
        if ($sx -lt $vs.Left) { $sx = $vs.Left }
        if ($sy -lt $vs.Top) { $sy = $vs.Top }
        Save-Crop $sx $sy 460 260 "$OUT/shot_tray.png"
    }
    default {
        Save-Crop $vs.Left $vs.Top $vs.Width $vs.Height "$OUT/shot_full.png"
    }
}

# Marker: PNG fully written.
("done target=$target at=$(Get-Date -Format o)") | Out-File "$OUT/shot.done" -Encoding ascii