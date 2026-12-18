# Runs one screen against the trial's tape on Windows and keeps its log.
#
#   bench/run-windows.ps1 -Name <name> -Exe <path> [-Env @{ NAME = "value" }]
#
# Starts the tape server (the same bench script as on Linux), then the
# screen, with its stderr and stdout in bench/out/<name>.log, each line
# stamped with seconds since the screen started. Peak working set and the
# time to the first visible window go in bench/out/<name>.json.
param(
  [Parameter(Mandatory)] [string] $Name,
  [Parameter(Mandatory)] [string] $Exe,
  [hashtable] $Env = @{}
)
$ErrorActionPreference = "Stop"
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$out = Join-Path $here "out"
New-Item -ItemType Directory -Force $out | Out-Null
$feed = Join-Path $here "..\feed\target\release\nsh-trial-feed.exe"

$tape = Start-Process -FilePath $feed -ArgumentList "--port 7311 --script bench --seed 7" -PassThru -NoNewWindow `
  -RedirectStandardError (Join-Path $out "$Name.feed.log")
Start-Sleep -Seconds 1

foreach ($k in $Env.Keys) { [Environment]::SetEnvironmentVariable($k, $Env[$k]) }
$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = (Resolve-Path $Exe).Path
$psi.UseShellExecute = $false
$psi.RedirectStandardError = $true
$psi.RedirectStandardOutput = $true
$lines = [System.Collections.Concurrent.ConcurrentQueue[string]]::new()
$clock = [System.Diagnostics.Stopwatch]::StartNew()
$proc = New-Object System.Diagnostics.Process
$proc.StartInfo = $psi
$handler = {
  if ($EventArgs.Data -ne $null) {
    $Event.MessageData.Q.Enqueue(("{0:F3} {1}" -f $Event.MessageData.C.Elapsed.TotalSeconds, $EventArgs.Data))
    if ($EventArgs.Data -match '(^| )done$') { $Event.MessageData.Done = $Event.MessageData.C.Elapsed.TotalSeconds }
  }
}
# Screens print `done` when the tape ends; one still open 2 s later is closed.
$data = [hashtable]::Synchronized(@{ Q = $lines; C = $clock; Done = $null })
Register-ObjectEvent -InputObject $proc -EventName ErrorDataReceived -Action $handler -MessageData $data | Out-Null
Register-ObjectEvent -InputObject $proc -EventName OutputDataReceived -Action $handler -MessageData $data | Out-Null
$proc.Start() | Out-Null
$proc.BeginErrorReadLine()
$proc.BeginOutputReadLine()

$peak = 0
$windowShown = $null
while (-not $proc.HasExited -and $clock.Elapsed.TotalSeconds -lt 120) {
  if ($data.Done -and $clock.Elapsed.TotalSeconds -gt $data.Done + 2) { break }
  try {
    $proc.Refresh()
    if ($proc.PeakWorkingSet64 -gt $peak) { $peak = $proc.PeakWorkingSet64 }
    if (-not $windowShown -and $proc.MainWindowHandle -ne 0) { $windowShown = $clock.Elapsed.TotalMilliseconds }
  } catch {}
  Start-Sleep -Milliseconds 20
}
if (-not $proc.HasExited) { $proc.Kill() }
$proc.WaitForExit()
Start-Sleep -Milliseconds 500
Stop-Process -Id $tape.Id -ErrorAction SilentlyContinue

$sorted = @()
$item = $null
while ($lines.TryDequeue([ref]$item)) { $sorted += $item }
$sorted | Sort-Object { [double]($_.Split(" ")[0]) } | Set-Content -Encoding utf8 (Join-Path $out "$Name.log")
@{
  name = $Name
  peak_working_set_mb = [math]::Round($peak / 1MB, 1)
  window_shown_ms = $windowShown
  exit_code = $proc.ExitCode
  size_mb = [math]::Round((Get-Item $Exe).Length / 1MB, 1)
  finished = [bool]$data.Done
} | ConvertTo-Json | Set-Content -Encoding utf8 (Join-Path $out "$Name.json")
Write-Host "wrote $out\$Name.log"
