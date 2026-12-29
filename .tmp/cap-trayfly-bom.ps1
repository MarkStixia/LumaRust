# Session 1: показать flyout через QA, захватить правый нижний угол (flyout + taskbar).
$ErrorActionPreference = "Stop"
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class CS {
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
}
"@
[CS]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
# QA: показать flyout (pin)
try {
  $c = New-Object Net.Sockets.TcpClient("127.0.0.1", 47831)
  $s = $c.GetStream(); $w = New-Object IO.StreamWriter($s)
  $w.Write("flyout"); $w.Flush(); Start-Sleep -Milliseconds 200; $c.Close()
} catch { "QA fail: $_" | Out-File I:/tmp/cap.err -Encoding ascii }
Start-Sleep -Milliseconds 900
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
$vs = [System.Windows.Forms.SystemInformation]::VirtualScreen
# Правый нижний угол: flyout у трея + taskbar. Берём 760x520 от правого нижнего края.
$sx = $vs.Right - 760; $sy = $vs.Bottom - 520
if ($sx -lt $vs.Left) { $sx = $vs.Left }
if ($sy -lt $vs.Top) { $sy = $vs.Top }
$bmp = New-Object System.Drawing.Bitmap 760, 520
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($sx, $sy, 0, 0, (New-Object System.Drawing.Size 760, 520))
$g.Dispose()
$bmp.Save("I:/tmp/shot_trayfly.png", [System.Drawing.Imaging.ImageFormat]::Png)
$bmp.Dispose()
"done at=$(Get-Date -Format o)" | Out-File I:/tmp/shot.done -Encoding ascii
