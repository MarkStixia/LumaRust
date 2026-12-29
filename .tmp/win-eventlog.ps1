Write-Output "--- Application Error events (lumarust, last 5) ---"
Get-WinEvent -FilterHashtable @{LogName='Application'; Level=2; ProviderName='Application Error'} -MaxEvents 30 -ErrorAction SilentlyContinue |
  Where-Object { $_.Message -like '*lumarust*' } |
  Select-Object -First 5 |
  ForEach-Object {
    Write-Output ("=== {0} ===" -f $_.TimeCreated)
    Write-Output $_.Message
  }
