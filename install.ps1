param(
    [switch]$NoStartup,
    [switch]$Launch
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
$ExeSrc = Join-Path $RepoRoot "target\release\timerust.exe"
$InstallDir = Join-Path $env:LOCALAPPDATA "Programs\TimeRust"
$ExeDst = Join-Path $InstallDir "timerust.exe"

if (-not (Test-Path -LiteralPath $ExeSrc)) {
    Write-Host "Building release binary..."
    Push-Location $RepoRoot
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
    Pop-Location
}

# Stop running instance if present before replacing binary
Get-Process -Name "timerust" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300

New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
Copy-Item -LiteralPath $ExeSrc -Destination $ExeDst -Force
Write-Host "Installed to $ExeDst"

if (-not $NoStartup) {
    $runKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
    Set-ItemProperty -Path $runKey -Name "TimeRust" -Value "`"$ExeDst`""
    Write-Host "Enabled per-user startup at $runKey\TimeRust"
}

if ($Launch) {
    Start-Process -FilePath $ExeDst
    Write-Host "Launched TimeRust."
}
