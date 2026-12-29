Write-Output "--- Latest 8 Application Error events (any app) ---"
Get-WinEvent -FilterHashtable @{LogName='Application'; Level=2; ProviderName='Application Error'} -MaxEvents 8 -ErrorAction SilentlyContinue |
  ForEach-Object {
    $m = $_.Message
    $app = ($m -split "`n")[0]
    Write-Output ("{0}  ::  {1}" -f $_.TimeCreated, $app.Trim())
  }
Write-Output "--- Current time ---"
Get-Date
