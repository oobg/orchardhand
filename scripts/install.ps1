<#
.SYNOPSIS
Install or remove ohand on Windows, for the current user only.

.DESCRIPTION
Needs no administrator rights and does not change PATH. Running it again
updates ohand and keeps the autostart as it was. orchardhand.install.json, in
%LOCALAPPDATA%\Programs, records what was installed, and nothing else is replaced
or removed.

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
    # Default: where it is installed, or %LOCALAPPDATA%\Programs\orchardhand.
    [string] $InstallDir
)
Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'

$TaskName = 'orchardhand'
$TaskAbout = 'orchardhand: lets AI agents control an iPhone'
$Programs = Join-Path $env:LOCALAPPDATA 'Programs'
$Record = Join-Path $Programs 'orchardhand.install.json'

# The program that this script installed last, and its hash.
$Installed = $null
if (Test-Path -LiteralPath $Record) {
    $Installed = Get-Content -LiteralPath $Record -Raw -Encoding UTF8 | ConvertFrom-Json
}
if (-not $InstallDir) {
    $InstallDir = if ($Installed) { Split-Path -Parent $Installed.Program } else { Join-Path $Programs 'orchardhand' }
}
if ($InstallDir -notmatch '^([A-Za-z]:[\\/]|\\\\)') {
    throw '-InstallDir must be a full path, such as C:\Tools\orchardhand.'
}
$Bin = Join-Path $InstallDir 'ohand.exe'
$Old = "$Bin.old"
if ($Installed -and $Installed.Program -ne $Bin -and (Test-Path -LiteralPath $Installed.Program)) {
    throw "ohand is installed as $($Installed.Program). Leave -InstallDir out to use that one."
}

function Test-Ohand([string] $File) {
    try { return "$(& $File --version)" -like 'ohand *' } catch { return $false }
}

function Get-Task { Get-ScheduledTask -TaskName $TaskName -TaskPath '\' -ErrorAction SilentlyContinue }

# The task, if this script made it for the installed program.
function Get-Autostart {
    $task = Get-Task
    if ($task -and $Installed -and $task.Description -eq $TaskAbout -and
        @($task.Actions).Count -eq 1 -and $task.Actions[0].Execute -eq $Installed.Program) { $task }
}

function Stop-Autostart {
    if (-not (Get-Autostart)) { return }
    Stop-ScheduledTask -TaskName $TaskName -TaskPath '\'
    for ($i = 0; $i -lt 50 -and (Get-Autostart).State -eq 'Running'; $i++) {
        Start-Sleep -Milliseconds 100
    }
}

function Remove-Autostart {
    if (-not (Get-Autostart)) {
        if (Get-Task) { Write-Output "Left the task $TaskName alone: this script did not make it, or it was changed since." }
        return
    }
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
        -Description $TaskAbout | Out-Null
}

if ($Autostart -and $NoAutostart) { throw 'Use either -Autostart or -NoAutostart.' }
if ($ServeArgs.Count -and -not $Autostart) { throw '-ServeArgs needs -Autostart.' }

# Never run, replace or remove something else that happens to have this name.
if (Test-Path -LiteralPath $Bin) {
    if (-not $Installed -or $Installed.Program -ne $Bin -or
        $Installed.Hash -ne (Get-FileHash -LiteralPath $Bin).Hash) {
        throw "$Bin was not installed by this script, or was changed since. Move it away first."
    }
}
if ($Autostart -and (Get-Task) -and -not (Get-Autostart)) {
    throw "The task $TaskName was not made by this script, or was changed since. Rename it first."
}

if ($Uninstall) {
    Remove-Autostart
    if (-not $Installed) {
        Write-Output "There is no ohand in $InstallDir."
        return
    }
    foreach ($file in $Bin, $Old, $Record) {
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
$replaced = Test-Path -LiteralPath $Bin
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
    if (Test-Path -LiteralPath $Bin) {
        if (Test-Path -LiteralPath $Old) { Remove-Item -LiteralPath $Old -Force }
        Move-Item -LiteralPath $Bin -Destination $Old
    }
    Move-Item -LiteralPath $new -Destination $Bin
    $Installed = [pscustomobject]@{ Program = $Bin; Hash = (Get-FileHash -LiteralPath $Bin).Hash }
    New-Item -ItemType Directory -Force -Path $Programs | Out-Null
    $Installed | ConvertTo-Json | Set-Content -LiteralPath $Record -Encoding UTF8
} finally {
    if (Test-Path -LiteralPath $new) { Remove-Item -LiteralPath $new -Force }
}
if ($replaced) {
    # Fails while the old version still runs. The next install removes it.
    Remove-Item -LiteralPath $Old -Force -ErrorAction SilentlyContinue
}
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
