$ErrorActionPreference = 'Continue'
"=== Application Error events (lumarust) ==="
Get-WinEvent -FilterHashtable @{LogName='Application'; ProviderName='Application Error'} -MaxEvents 20 -ErrorAction SilentlyContinue |
  Where-Object { $_.Message -match 'lumarust' } |
  Select-Object -First 3 |
  ForEach-Object { "--- $($_.TimeCreated) ---"; $_.Message }
"=== WER events ==="
Get-WinEvent -FilterHashtable @{LogName='Application'; ProviderName='Windows Error Reporting'} -MaxEvents 30 -ErrorAction SilentlyContinue |
  Where-Object { $_.Message -match 'lumarust' } |
  Select-Object -First 2 |
  ForEach-Object { "--- $($_.TimeCreated) ---"; ($_.Message -split "`n" | Select-Object -First 25) -join "`n" }