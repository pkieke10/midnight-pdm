#requires -Version 5.1
<#
.SYNOPSIS
  Midnight PDM — Windows quick setup.

.DESCRIPTION
  Installs pdm-daemon / pdm-cli / pdm-ui for the current user, writes
  client.toml, and registers pdm-daemon to start at logon.

  Binaries come from (in order):
    1. -BinDir <path>            prebuilt binaries
    2. cargo build --release     if Rust is installed
    3. GitHub Releases           latest midnight-pdm-windows-x64.zip

.EXAMPLE
  .\windows-setup.ps1 -Server https://pdm.example.com:8443 -Username alice -Password secret -VaultPath D:\CAD_Vault
  .\windows-setup.ps1 -Token <api-token> -Username alice -VaultPath D:\CAD_Vault
#>
param(
    [string]$Server,
    [string]$Username,
    [string]$Password,
    [string]$Token,
    [Parameter(Mandatory=$true)][string]$VaultPath,
    [string]$VaultId = "main",
    [string]$BinDir
)

$ErrorActionPreference = "Stop"
$InstallDir = Join-Path $env:LOCALAPPDATA "Programs\MidnightPDM"
$ConfigDir  = Join-Path $env:APPDATA "pdm"
$StateDir   = Join-Path $env:LOCALAPPDATA "pdm\daemon"

function Say($m) { Write-Host "==> $m" -ForegroundColor Cyan }

# ---------- 1. get binaries ----------
$binaries = @("pdm-daemon.exe","pdm-cli.exe","pdm-ui.exe")
$have = { param($d) $binaries | ForEach-Object { Test-Path (Join-Path $d $_) } | Where-Object { -not $_ } }

if ($BinDir -and -not (& $have $BinDir)) {
    $src = $BinDir
} elseif (Get-Command cargo -ErrorAction SilentlyContinue) {
    Say "Building release binaries with cargo..."
    Push-Location $PSScriptRoot\..
    cargo build --release -p pdm-daemon -p pdm-cli -p pdm-ui
    Pop-Location
    $src = Join-Path $PSScriptRoot "..\target\release"
} else {
    Say "No cargo found — downloading latest GitHub release..."
    $zip = Join-Path $env:TEMP "midnight-pdm-win.zip"
    Invoke-WebRequest -Uri "https://github.com/pkieke10/midnight-pdm/releases/latest/download/midnight-pdm-windows-x64.zip" -OutFile $zip
    $src = Join-Path $env:TEMP "midnight-pdm-win"
    Expand-Archive -Path $zip -DestinationPath $src -Force
}

if (& $have $src) { throw "Binaries not found in $src (expected pdm-daemon.exe, pdm-cli.exe, pdm-ui.exe)" }

# ---------- 2. install ----------
New-Item -ItemType Directory -Force $InstallDir, $ConfigDir, $StateDir | Out-Null
foreach ($b in $binaries) {
    Copy-Item (Join-Path $src $b) (Join-Path $InstallDir $b) -Force
}
Say "Installed binaries to $InstallDir"

# PATH (user-level)
$userPath = [Environment]::GetEnvironmentVariable("Path","User")
if ($userPath -notlike "*$InstallDir*") {
    [Environment]::SetEnvironmentVariable("Path", "$userPath;$InstallDir", "User")
    Say "Added $InstallDir to user PATH (new shells only)"
}

# ---------- 3. client.toml ----------
if (-not $Token -and $Password) {
    if (-not $Server -or -not $Username) { throw "Password login requires -Server and -Username" }
    Say "Exchanging password for device token..."
    $login = Invoke-RestMethod -Method Post -Uri "$($Server.TrimEnd('/'))/api/v1/auth/login" `
        -ContentType "application/json" -Body (@{username=$Username; password=$Password} | ConvertTo-Json)
    $sess = Invoke-RestMethod -Method Post -Uri "$($Server.TrimEnd('/'))/api/v1/auth/session" `
        -Headers @{Authorization="Bearer $($login.token)"} -ContentType "application/json" `
        -Body (@{ttl_days=3650} | ConvertTo-Json)
    $Token = $sess.token
}
if (-not $Token) { throw "Provide -Token or -Password" }
if (-not $Server) { $Server = "http://127.0.0.1:8443" }
if (-not $Username) { $Username = "user" }

$toml = @"
server_url = "$($Server.TrimEnd('/'))"
token = "$Token"
username = "$Username"
device_id = ""
vault_path = "$($VaultPath -replace '\\','\\')"
vault_id = "$VaultId"
debounce_ms = 1000
sync_interval_secs = 15
lock_ttl_secs = 7200
auto_lock_extensions = [".sldprt", ".sldasm", ".slddrw", ".step", ".stp"]
ignore_patterns = []
"@
Set-Content -Path (Join-Path $ConfigDir "client.toml") -Value $toml -Encoding UTF8
Say "Wrote $ConfigDir\client.toml"

# ---------- 4. autostart daemon at logon ----------
$runKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
New-Item -Path $runKey -Force | Out-Null
Set-ItemProperty -Path $runKey -Name "MidnightPDMDaemon" `
    -Value "`"$InstallDir\pdm-daemon.exe`""
Say "Registered pdm-daemon to start at logon"

# ---------- 5. desktop shortcut for pdm-ui ----------
$ws = New-Object -ComObject WScript.Shell
$lnk = $ws.CreateShortcut("$env:USERPROFILE\Desktop\Midnight PDM.lnk")
$lnk.TargetPath = "$InstallDir\pdm-ui.exe"
$lnk.WorkingDirectory = $InstallDir
$lnk.Save()

Say "Done. Launch 'Midnight PDM' from the desktop, or run: pdm-ui / pdm-cli status"
Say "Logs/state: $StateDir   Config: $ConfigDir\client.toml"
