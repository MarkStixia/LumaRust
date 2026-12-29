$t = Get-ScheduledTask -TaskName "LumaShot" -ErrorAction SilentlyContinue
if ($t) {
  Write-Output ("LumaShot principal: LogonType={0} RunLevel={1} UserId={2}" -f $t.Principal.LogonType, $t.Principal.RunLevel, $t.Principal.UserId)
  Write-Output ("Action: {0}" -f ($t.Actions | ForEach-Object { $_.Execute + ' ' + $_.Arguments }))
} else { Write-Output "LumaShot not found" }
$t2 = Get-ScheduledTask -TaskName "LumaFlyRect" -ErrorAction SilentlyContinue
if ($t2) { Write-Output ("LumaFlyRect principal: LogonType={0} UserId={1}" -f $t2.Principal.LogonType, $t2.Principal.UserId) }
