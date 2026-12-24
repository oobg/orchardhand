<#
.SYNOPSIS
Install or remove ohand on Windows, for the current user only.

.DESCRIPTION
Needs no administrator rights and does not change PATH. Running it again
updates ohand and keeps the autostart as it was.

.EXAMPLE
scripts\install.ps1
Build from this checkout and install.

.EXAMPLE
scripts\install.ps1 -From ohand.exe -Autostart -ServeArgs '--port','7718'
Install an ohand that is already built, and run "ohand serve --port 7718" at sign-in.

.EXAMPLE
scripts\install.ps1 -Uninstall
#>
[CmdletBinding(DefaultParameterSetName = 'Install')]
param(
    # An ohand.exe that is already built.
    [Parameter(ParameterSetName = 'Install')] [string] $From,
    # Run "ohand serve" when you sign in.
    [Parameter(ParameterSetName = 'Install')] [switch] $Autostart,
    # What to add to "ohand serve".
    [Parameter(ParameterSetName = 'Install')] [string[]] $ServeArgs = @(),
    # Stop running it at sign-in.
    [Parameter(ParameterSetName = 'Install')] [switch] $NoAutostart,
    [Parameter(ParameterSetName = 'Uninstall', Mandatory)] [switch] $Uninstall,
    [string] $InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs\orchardhand')
)
Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'

$Bin = Join-Path $InstallDir 'ohand.exe'
$Old = "$Bin.old"
$TaskName = 'orchardhand'

function Test-Ohand([string] $File) {
    try { return "$(& $File --version)" -like 'ohand *' } catch { return $false }
}

function Get-Autostart {
    Get-ScheduledTask -TaskName $TaskName -TaskPath '\' -ErrorAction SilentlyContinue
}

function Stop-Autostart {
    if (-not (Get-Autostart)) { return }
    Stop-ScheduledTask -TaskName $TaskName -TaskPath '\'
    for ($i = 0; $i -lt 50 -and (Get-Autostart).State -eq 'Running'; $i++) {
        Start-Sleep -Milliseconds 100
    }
}

function Remove-Autostart {
    if (-not (Get-Autostart)) { return }
    Stop-Autostart
    Unregister-ScheduledTask -TaskName $TaskName -TaskPath '\' -Confirm:$false
}

# Windows programs split their command line themselves, by these rules:
# https://learn.microsoft.com/cpp/c-language/parsing-c-command-line-arguments
function ConvertTo-Argument([string] $Text) {
    $Text = $Text -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1'
    return '"' + $Text + '"'
}

$ServeLine = (@('serve') + $ServeArgs | ForEach-Object { ConvertTo-Argument $_ }) -join ' '

function Test-ServeLine([string] $File) {
    $start = New-Object Diagnostics.ProcessStartInfo $File, "$ServeLine --help"
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $process = [Diagnostics.Process]::Start($start)
    $process.StandardOutput.ReadToEnd() | Out-Null
    $process.WaitForExit()
    return $process.ExitCode -eq 0
}

function Register-Autostart {
    $me = [Security.Principal.WindowsIdentity]::GetCurrent().Name
    $action = New-ScheduledTaskAction -Execute $Bin -Argument $ServeLine
    # The second trigger starts it again after it stopped, for example because
    # Tailscale was off. While it runs, further starts are ignored.
    $triggers = @(
        (New-ScheduledTaskTrigger -AtLogOn -User $me),
        (New-ScheduledTaskTrigger -Once -At (Get-Date) -RepetitionInterval (New-TimeSpan -Minutes 5))
    )
    $settings = New-ScheduledTaskSettingsSet -MultipleInstances IgnoreNew `
        -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
    $principal = New-ScheduledTaskPrincipal -UserId $me -LogonType Interactive -RunLevel Limited
    Register-ScheduledTask -TaskName $TaskName -TaskPath '\' -Action $action -Trigger $triggers `
        -Settings $settings -Principal $principal -Force `
        -Description 'orchardhand: lets AI agents control an iPhone' | Out-Null
}

if ($Autostart -and $NoAutostart) { throw 'Use either -Autostart or -NoAutostart.' }
if ($ServeArgs.Count -and -not $Autostart) { throw '-ServeArgs needs -Autostart.' }

# Never touch something else that happens to have this name.
if ((Test-Path -LiteralPath $Bin) -and -not (Test-Ohand $Bin)) {
    throw "$Bin exists but is not an ohand that this script installed."
}

if ($Uninstall) {
    Remove-Autostart
    foreach ($file in $Bin, $Old) {
        if (Test-Path -LiteralPath $file) { Remove-Item -LiteralPath $file -Force }
    }
    if ((Test-Path -LiteralPath $InstallDir) -and -not (Get-ChildItem -LiteralPath $InstallDir -Force)) {
        Remove-Item -LiteralPath $InstallDir
    }
    Write-Output 'Removed ohand. Pairing files and downloads were not touched.'
    return
}

if (-not $From) {
    $repo = Split-Path -Parent $PSScriptRoot
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        throw 'Building needs Rust (https://rustup.rs). To install a built ohand use -From FILE.'
    }
    & cargo build --release --locked --manifest-path "$repo\Cargo.toml" --target-dir "$repo\target"
    if ($LASTEXITCODE -ne 0) { throw 'The build failed.' }
    $From = "$repo\target\release\ohand.exe"
}
if (-not (Test-Path -LiteralPath $From -PathType Leaf)) { throw "There is no file $From" }

# Copy and check first, so that a failure leaves the old version in place.
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
$new = Join-Path $InstallDir "ohand-$([Guid]::NewGuid().ToString('N')).exe"
try {
    Copy-Item -LiteralPath $From -Destination $new
    if (-not (Test-Ohand $new)) { throw "$From does not run on this computer." }
    # Finds mistakes now instead of at the next sign-in.
    if ($Autostart -and -not (Test-ServeLine $new)) {
        throw 'ohand serve does not accept these arguments.'
    }
    Stop-Autostart
    # A running program cannot be replaced, but it can be renamed.
    if (Test-Path -LiteralPath $Old) { Remove-Item -LiteralPath $Old -Force }
    if (Test-Path -LiteralPath $Bin) { Move-Item -LiteralPath $Bin -Destination $Old }
    Move-Item -LiteralPath $new -Destination $Bin
} finally {
    if (Test-Path -LiteralPath $new) { Remove-Item -LiteralPath $new -Force }
}
# Fails while the old version still runs. The next install removes it.
Remove-Item -LiteralPath $Old -Force -ErrorAction SilentlyContinue
Write-Output "Installed $(& $Bin --version) as $Bin"

if ($Autostart) { Register-Autostart }
if ($NoAutostart) { Remove-Autostart }
if (Get-Autostart) {
    Start-ScheduledTask -TaskName $TaskName -TaskPath '\'
    Write-Output 'ohand serve starts when you sign in, in its own window, and is starting now.'
}
if (($env:Path -split ';') -notcontains $InstallDir) {
    Write-Output "To run it by name, add $InstallDir to your PATH."
}
