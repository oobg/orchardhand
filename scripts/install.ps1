<#
.SYNOPSIS
Install or remove ohand on Windows, for the current user only.

.DESCRIPTION
Needs no administrator rights and does not change PATH. Running it again
updates ohand and keeps the autostart as it was. orchardhand.install.json, in
%LOCALAPPDATA%\Programs, records what was installed, and nothing else is replaced
or removed. After the first installation in a terminal, "ohand setup" begins by
itself.

.EXAMPLE
scripts\install.ps1
Build from this checkout and install.

.EXAMPLE
scripts\install.ps1 -Download
Install the newest release instead. Without a checkout around it, it always does that:
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/oobg/orchardhand/main/scripts/install.ps1)))
$env:OHAND_DOWNLOADS can name a folder that already has the files of a release.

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
    # Install the newest release.
    [Parameter(ParameterSetName = 'Install')] [switch] $Download,
    # Run "ohand serve" when you sign in. Without -ServeArgs, earlier ones stay.
    [Parameter(ParameterSetName = 'Install')] [switch] $Autostart,
    # What to add to "ohand serve".
    [Parameter(ParameterSetName = 'Install')] [string[]] $ServeArgs = @(),
    # Stop running it at sign-in.
    [Parameter(ParameterSetName = 'Install')] [switch] $NoAutostart,
    # Never begin "ohand setup" afterwards.
    [Parameter(ParameterSetName = 'Install')] [switch] $NoSetup,
    # Only say why the rest would not work.
    [Parameter(ParameterSetName = 'Install')] [switch] $Check,
    # For "ohand update": only go on when this script installed that program.
    [Parameter(ParameterSetName = 'Install')] [string] $Replaces,
    # The same: fail when it does not start at sign-in.
    [Parameter(ParameterSetName = 'HasAutostart', Mandatory)] [switch] $HasAutostart,
    # Only stop running it at sign-in.
    [Parameter(ParameterSetName = 'RemoveAutostart', Mandatory)] [switch] $RemoveAutostart,
    [Parameter(ParameterSetName = 'Uninstall', Mandatory)] [switch] $Uninstall,
    # Default: where it is installed, or .local\bin, bin or .cargo\bin in the user's
    # folder if that is in PATH already and only theirs to change, or %LOCALAPPDATA%\Programs\orchardhand.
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
$Usual = '.local\bin', 'bin', '.cargo\bin' | ForEach-Object { Join-Path $env:USERPROFILE $_ }

function Test-InPath([string] $Folder) {
    return @($env:Path -split ';' | ForEach-Object { $_.TrimEnd('\') }) -contains $Folder.TrimEnd('\')
}

# Whether other users can change what is in this folder, also through a folder above it or
# where a link points. What is above the folder of the user is not looked at.
function Test-Shared([string] $Folder, [bool] $IsAbove = $false) {
    # Deleting, or changing who may do that. Also for "everything".
    $replaces = 0x40 -bor 0x10000 -bor 0x40000 -bor 0x80000 -bor 0x10000000
    # Writing and adding too. That is usual in C:\, and replaces nothing that is there.
    $changes = $replaces -bor 0x2 -bor 0x4 -bor 0x40000000
    # The user, Windows itself, administrators, and whoever makes a file.
    $trusted = @([Security.Principal.WindowsIdentity]::GetCurrent().User.Value, 'S-1-5-18', 'S-1-5-32-544', 'S-1-3-0', 'S-1-3-4',
        'S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464')
    while ($Folder) {
        if (Test-Path -LiteralPath $Folder -PathType Container) {
            $acl = Get-Acl -LiteralPath $Folder
            $owner = $acl.GetOwner([Security.Principal.SecurityIdentifier])
            if (-not $owner -or $trusted -notcontains $owner.Value) { return $true }
            $wanted = if ($IsAbove) { $replaces } else { $changes }
            $found = @($acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier]) | Where-Object {
                $_.AccessControlType -eq 'Allow' -and ([int] $_.FileSystemRights -band $wanted) -and
                    $trusted -notcontains $_.IdentityReference.Value -and
                    # Some are only for what is made in it later.
                    -not ($IsAbove -and ($_.PropagationFlags -band [Security.AccessControl.PropagationFlags]::InheritOnly))
            })
            if ($found.Count) { return $true }
            if ($Folder.TrimEnd('\') -eq "$env:USERPROFILE".TrimEnd('\')) { return $false }
            $item = Get-Item -LiteralPath $Folder -Force
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
                foreach ($target in @($item.Target | Where-Object { $_ })) {
                    if (-not [IO.Path]::IsPathRooted($target)) { $target = Join-Path (Split-Path -Parent $Folder) $target }
                    if (Test-Shared $target $IsAbove) { return $true }
                }
            }
        }
        $IsAbove = $true
        $Folder = Split-Path -Parent $Folder
    }
    return $false
}
function Assert-NotShared([string] $Folder) {
    if (Test-Shared $Folder) {
        throw "Other users can change $Folder or a folder above it, so ohand must not start by itself there. Look at it with: icacls"
    }
}

if ($Replaces -and (-not $Installed -or [IO.Path]::GetFullPath($Replaces) -ne [IO.Path]::GetFullPath($Installed.Program))) {
    throw "$Replaces was not installed by this script."
}

if (-not $InstallDir) {
    $InstallDir = if ($Installed) { Split-Path -Parent $Installed.Program } else {
        $found = $Usual | Where-Object { (Test-InPath $_) -and (Test-Path -LiteralPath $_ -PathType Container) -and -not (Test-Shared $_) } |
            Select-Object -First 1
        if ($found) { $found } else { Join-Path $Programs 'orchardhand' }
    }
}
if ($InstallDir -notmatch '^([A-Za-z]:[\\/]|\\\\)') {
    throw '-InstallDir must be a full path, such as C:\Tools\orchardhand.'
}
$Bin = Join-Path $InstallDir 'ohand.exe'
$Old = "$Bin.old"
# Fails for one that still runs. The next install removes it.
function Remove-Old {
    Get-ChildItem -LiteralPath $InstallDir -Filter 'ohand.exe*.old' -Force -ErrorAction SilentlyContinue |
        Remove-Item -Force -ErrorAction SilentlyContinue
}
if ($Installed -and $Installed.Program -ne $Bin -and (Test-Path -LiteralPath $Installed.Program)) {
    throw "ohand is installed as $($Installed.Program). Leave -InstallDir out to use that one."
}

$isFirst = -not $Installed

function Test-Ohand([string] $File) {
    try { return "$(& $File --version)" -like 'ohand *' } catch { return $false }
}

# Puts the checked program of the newest release into the folder, and returns it.
function Get-Release([string] $Folder) {
    $from = $env:OHAND_DOWNLOADS
    if (-not $from) { $from = 'https://github.com/oobg/orchardhand/releases/latest/download' }
    $isWeb = $from -like 'https://*'
    if (-not $isWeb -and $from -notmatch '^([A-Za-z]:[\\/]|\\\\)') {
        throw 'OHAND_DOWNLOADS must be a full path or begin with https://.'
    }
    if (-not [Environment]::Is64BitOperatingSystem) { throw 'There is no download for 32-bit Windows.' }
    $name = 'ohand-x86_64-pc-windows-msvc.zip'
    Write-Host "Getting $name"
    $ProgressPreference = 'SilentlyContinue' # Showing it makes a download much slower.
    foreach ($file in 'SHA256SUMS', $name) {
        $to = Join-Path $Folder $file
        if (-not $isWeb) { Copy-Item -LiteralPath (Join-Path $from $file) -Destination $to; continue }
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        try { Invoke-WebRequest -UseBasicParsing -Uri "$from/$file" -OutFile $to }
        catch { throw "Could not download $from/$file. There may be no release yet. $_" }
    }
    $zip = Join-Path $Folder $name
    $line = "$((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant())  $name"
    if (@(Get-Content -LiteralPath (Join-Path $Folder 'SHA256SUMS')) -cnotcontains $line) {
        throw "$name does not have the checksum of the release, so it was not used."
    }
    $all = Join-Path $Folder 'all'
    Expand-Archive -LiteralPath $zip -DestinationPath $all
    return Join-Path $all 'ohand.exe'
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

if ($HasAutostart) {
    if (-not (Get-Autostart)) { throw 'ohand does not start when you sign in.' }
    return
}

if ($RemoveAutostart) {
    if (Get-Autostart) {
        Remove-Autostart
        Write-Output 'ohand does not start when you sign in any more.'
    } elseif (Get-Task) {
        throw "The task $TaskName was not made by this script, or was changed since. Remove it yourself if it is not needed."
    } else {
        Write-Output 'ohand does not start when you sign in.'
    }
    return
}

if ($Autostart -and $NoAutostart) { throw 'Use either -Autostart or -NoAutostart.' }
if ($Download -and $From) { throw 'Use either -Download or -From.' }
if ($ServeArgs.Count -and -not $Autostart) { throw '-ServeArgs needs -Autostart.' }

# Never run, replace or remove something else that happens to have this name.
if (Test-Path -LiteralPath $Bin) {
    if (-not $Installed -or $Installed.Program -ne $Bin -or
        $Installed.Hash -ne (Get-FileHash -LiteralPath $Bin).Hash) {
        throw "$Bin was not installed by this script, or was changed since. Move it away first."
    }
}
$runsAtLogin = $Autostart
# Also when it was installed there before, or the owner named the folder.
if ($runsAtLogin) { Assert-NotShared $InstallDir }
elseif (-not $NoAutostart -and -not $Uninstall -and (Get-Autostart) -and (Test-Shared $InstallDir)) {
    Write-Warning "ohand starts by itself from $InstallDir, but other users can change that folder or one above it. Look at it with: icacls"
}
if ($Autostart -and (Get-Task) -and -not (Get-Autostart)) {
    throw "The task $TaskName was not made by this script, or was changed since. Rename it first."
}

if ($Autostart -and -not $PSBoundParameters.ContainsKey('ServeArgs') -and (Get-Autostart)) {
    if ($Installed.Program -ne $Bin) {
        throw "The autostart is for $($Installed.Program), which is gone. Give its -ServeArgs again."
    }
    $Autostart = $false
    Write-Output 'Keeping the arguments of the autostart that is there.'
}

if ($Uninstall) {
    Remove-Autostart
    if (-not $Installed) {
        Write-Output "There is no ohand in $InstallDir."
        return
    }
    Remove-Old
    foreach ($file in $Bin, $Old, $Record) {
        if (Test-Path -LiteralPath $file) { Remove-Item -LiteralPath $file -Force }
    }
    # The usual folders are for other programs too.
    if ($Usual -notcontains $InstallDir -and (Test-Path -LiteralPath $InstallDir) -and -not (Get-ChildItem -LiteralPath $InstallDir -Force)) {
        Remove-Item -LiteralPath $InstallDir
    }
    Write-Output 'Removed ohand. Pairing files and downloads were not touched.'
    return
}

if ($Check) { return }

# Copying and checking comes before replacing, so that a failure leaves the old
# version in place.
$work = $null
$new = $null
$noted = $null
try {
    $repo = if ($PSScriptRoot) { Split-Path -Parent $PSScriptRoot }
    $isCheckout = $repo -and (Test-Path -LiteralPath "$repo\Cargo.toml") -and
        (Get-Content -LiteralPath "$repo\Cargo.toml") -ccontains 'name = "orchardhand"'
    if (-not $From -and ($Download -or -not $isCheckout)) {
        $work = Join-Path ([IO.Path]::GetTempPath()) "ohand-$([Guid]::NewGuid().ToString('N'))"
        New-Item -ItemType Directory -Path $work | Out-Null
        $From = Get-Release $work
    } elseif (-not $From) {
        if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
            throw 'Building needs Rust (https://rustup.rs). To install a built ohand use -Download.'
        }
        # With a target in the settings of cargo, it goes to a folder of its own. Only that
        # part of the path is used, because other letters may not arrive as they are.
        $said = & cargo build --release --locked --manifest-path "$repo\Cargo.toml" --target-dir "$repo\target" `
            --message-format=json-render-diagnostics
        if ($LASTEXITCODE -ne 0) { throw 'The build failed.' }
        $built = $said | Select-String -CaseSensitive '"executable":".*\\\\target\\\\((?:[^\\"]+\\\\)?release\\\\ohand\.exe)"' |
            ForEach-Object { $_.Matches[0].Groups[1].Value.Replace('\\', '\') }
        if (-not $built) { throw 'cargo did not say where it put ohand.' }
        $From = "$repo\target\$built"
    }
    if (-not (Test-Path -LiteralPath $From -PathType Leaf)) { throw "There is no file $From" }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    if ($runsAtLogin) { Assert-NotShared $InstallDir }
    $replaced = Test-Path -LiteralPath $Bin
    $new = Join-Path $InstallDir "ohand-$([Guid]::NewGuid().ToString('N')).exe"
    Copy-Item -LiteralPath $From -Destination $new
    if (-not (Test-Ohand $new)) { throw "$From does not run on this computer." }
    # Finds mistakes now instead of at the next sign-in.
    if ($Autostart -and -not (Test-ServeLine $new)) {
        throw 'ohand serve does not accept these arguments.'
    }
    # Without a record nothing could replace or remove it later. So that is written before,
    # and when it cannot get its place, the old version comes back.
    New-Item -ItemType Directory -Force -Path $Programs | Out-Null
    $next = [pscustomobject]@{ Program = $Bin; Hash = (Get-FileHash -LiteralPath $new).Hash }
    $noted = "$Record.new"
    $next | ConvertTo-Json | Set-Content -LiteralPath $noted -Encoding UTF8
    Stop-Autostart
    $isMoved = $false
    try {
        # A running program cannot be replaced, but it can be renamed.
        if (Test-Path -LiteralPath $Bin) {
            Remove-Old
            # Such as "ohand update", which puts the version before it back.
            if (Test-Path -LiteralPath $Old) { $Old = "$Bin.$([Guid]::NewGuid().ToString('N')).old" }
            Move-Item -LiteralPath $Bin -Destination $Old
            $isMoved = $true
        }
        Move-Item -LiteralPath $new -Destination $Bin
        Move-Item -LiteralPath $noted -Destination $Record -Force
    } catch {
        $why = $_
        # Only what this put there: before the old one was moved, that is still in its place.
        if (($isMoved -or -not $replaced) -and (Test-Path -LiteralPath $Bin)) { Move-Item -LiteralPath $Bin -Destination $new }
        if ($isMoved) { Move-Item -LiteralPath $Old -Destination $Bin }
        if (Get-Autostart) { Start-ScheduledTask -TaskName $TaskName -TaskPath '\' }
        throw "Nothing was installed: $why"
    }
    $Installed = $next
} finally {
    # Windows can hold a program for a moment after it ended.
    for ($i = 0; $new -and $i -lt 50 -and (Test-Path -LiteralPath $new); $i++) {
        if ($i) { Start-Sleep -Milliseconds 100 }
        Remove-Item -LiteralPath $new -Force -ErrorAction SilentlyContinue
    }
    if ($work) { Remove-Item -LiteralPath $work -Recurse -Force }
    if ($noted) { Remove-Item -LiteralPath $noted -Force -ErrorAction SilentlyContinue }
}
if ($replaced) { Remove-Old }
Write-Output "Installed $(& $Bin --version) as $Bin"

if ($Autostart) { Register-Autostart }
if ($NoAutostart) { Remove-Autostart }
if (Get-Autostart) {
    Start-ScheduledTask -TaskName $TaskName -TaskPath '\'
    Write-Output 'ohand serve starts when you sign in, in its own window, and is starting now.'
}

# An update leaves everything as it is, and whoever wants the autostart has an iPhone.
if ($NoSetup -or -not $isFirst -or (Get-Autostart)) {
    # Nothing to begin.
} elseif ([Environment]::UserInteractive -and -not [Console]::IsInputRedirected -and -not [Console]::IsOutputRedirected) {
    # Not with "&": where the output of this script goes into a variable or a pipe, the
    # owner would not see what setup asks. This one always has the window itself.
    $start = New-Object Diagnostics.ProcessStartInfo $Bin, 'setup'
    $start.UseShellExecute = $false
    $setup = [Diagnostics.Process]::Start($start)
    $setup.WaitForExit()
    # The installation is done, however this ended.
    $global:LASTEXITCODE = 0
} else {
    Write-Output "To connect your iPhone, run: & '$Bin' setup"
}
# Last, where it is still seen after a long setup. The owner decides whether to run it.
if (-not (Test-InPath $InstallDir)) {
    $quoted = $InstallDir -replace "'", "''"
    Write-Output 'To run it by name, copy this line, and then open a new terminal:'
    Write-Output "  [Environment]::SetEnvironmentVariable('Path', [Environment]::GetEnvironmentVariable('Path', 'User') + ';$quoted', 'User')"
}
