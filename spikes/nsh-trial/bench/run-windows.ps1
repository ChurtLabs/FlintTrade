# Runs one screen against the trial's tape on Windows and keeps its log.
#
#   bench/run-windows.ps1 -Name <name> -Exe <path> [-Env @{ NAME = "value" }]
#
# Starts the tape server (the same bench script as on Linux), then the
# screen, with its stderr and stdout in bench/out/<name>.log, each line
# stamped with seconds since the screen started. Peak working set and the
# time to the first visible window go in bench/out/<name>.json.
#
# A packaged NSH app is a Windows GUI program, so its stderr goes nowhere;
# pass -AppLog with the app.log its runner writes (in %APPDATA%\<app id>\logs)
# and those lines join the screen's log, stamped the same way.
param(
  [Parameter(Mandatory)] [string] $Name,
  [Parameter(Mandatory)] [string] $Exe,
  [hashtable] $Env = @{},
  [string] $AppLog = ""
)
$ErrorActionPreference = "Stop"
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$out = Join-Path $here "out"
New-Item -ItemType Directory -Force $out | Out-Null
$feed = Join-Path $here "..\feed\target\release\nsh-trial-feed.exe"

$tape = Start-Process -FilePath $feed -ArgumentList "--port 7311 --script bench --seed 7" -PassThru -NoNewWindow `
  -RedirectStandardError (Join-Path $out "$Name.feed.log")
Start-Sleep -Seconds 1

if ($AppLog -and (Test-Path -LiteralPath $AppLog)) { Remove-Item -LiteralPath $AppLog }
foreach ($k in $Env.Keys) { [Environment]::SetEnvironmentVariable($k, $Env[$k]) }
$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = (Resolve-Path $Exe).Path
$psi.UseShellExecute = $false
$psi.RedirectStandardError = $true
$psi.RedirectStandardOutput = $true
$lines = [System.Collections.Concurrent.ConcurrentQueue[string]]::new()
$clock = [System.Diagnostics.Stopwatch]::StartNew()
$startUtc = [DateTime]::UtcNow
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
$tick = 0
while (-not $proc.HasExited -and $clock.Elapsed.TotalSeconds -lt 120) {
  if ($data.Done -and $clock.Elapsed.TotalSeconds -gt $data.Done + 2) { break }
  $tick++
  if ($AppLog -and -not $data.Done -and ($tick % 25 -eq 0) -and (Test-Path -LiteralPath $AppLog)) {
    if (Select-String -LiteralPath $AppLog -Pattern '(^| )done$' -Quiet) { $data.Done = $clock.Elapsed.TotalSeconds }
  }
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
# The runner's file: `<UTC time> <LEVEL> <target>: <message>`, restamped as
# seconds since the screen started.
if ($AppLog -and (Test-Path -LiteralPath $AppLog)) {
  foreach ($line in Get-Content -LiteralPath $AppLog) {
    $at = $line.Split(" ")[0]
    $when = [DateTime]::MinValue
    if ([DateTime]::TryParse($at, [Globalization.CultureInfo]::InvariantCulture, [Globalization.DateTimeStyles]::AdjustToUniversal -bor [Globalization.DateTimeStyles]::AssumeUniversal, [ref]$when)) {
      $sorted += ("{0:F3} {1}" -f ($when - $startUtc).TotalSeconds, $line.Substring($at.Length + 1))
    }
  }
} elseif ($AppLog) {
  Write-Host "no app log at $AppLog"
}
[string[]]$ordered = @($sorted | Sort-Object { [double]($_.Split(" ")[0]) })
[IO.File]::WriteAllLines((Join-Path $out "$Name.log"), $ordered)
@{
  name = $Name
  peak_working_set_mb = [math]::Round($peak / 1MB, 1)
  window_shown_ms = $windowShown
  exit_code = $proc.ExitCode
  size_mb = [math]::Round((Get-Item $Exe).Length / 1MB, 1)
  finished = [bool]$data.Done
} | ConvertTo-Json | Set-Content -Encoding utf8 (Join-Path $out "$Name.json")
Write-Host "wrote $out\$Name.log ($($ordered.Count) lines)"
