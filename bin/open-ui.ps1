param(
  [switch]$Browser
)

$ErrorActionPreference = "SilentlyContinue"
$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$exe = Join-Path $root "unlimited-ui.exe"
$url = "http://127.0.0.1:8790"
$status = $null

try {
  $status = Invoke-RestMethod -Uri "$url/api/status" -TimeoutSec 2
} catch { }

if (-not $status -and (Test-Path $exe)) {
  Start-Process -FilePath $exe -WorkingDirectory $root
  for ($i = 0; $i -lt 20; $i++) {
    Start-Sleep -Milliseconds 250
    try {
      $status = Invoke-RestMethod -Uri "$url/api/status" -TimeoutSec 2
      if ($status) { break }
    } catch { }
  }
}

if ($status) {
  $proxy = if ($status.proxy_running) { "online (pid $($status.proxy_pid))" } else { "offline" }
  $auto = if ($status.autostart) { "enabled" } else { "disabled" }
  "OpenCode Unlimited UI: $url | proxy: $proxy | auto-launch: $auto"
  if ($Browser) { Start-Process $url }
} else {
  "OpenCode Unlimited backend is not running. Start $exe first."
}
