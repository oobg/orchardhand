# Tests scripts/install.ps1 with a built ohand. Registers a real autostart for
# the current user and removes it, so it is meant for CI.
param([Parameter(Mandatory)] [string] $Ohand)
$ErrorActionPreference = 'Stop'
$Ohand = (Resolve-Path $Ohand).Path
$install = Join-Path $PSScriptRoot '..\scripts\install.ps1'
$tmp = Join-Path ([IO.Path]::GetTempPath()) "ohand $([Guid]::NewGuid().ToString('N'))"
$dir = Join-Path $tmp 'bin'
$bin = Join-Path $dir 'ohand.exe'

function Assert([bool] $Ok, [string] $What) { if (-not $Ok) { throw "FAILED: $What" } }
function Assert-Refused([scriptblock] $Block, [string] $What) {
    $refused = $false
    try { & $Block 2>&1 | Out-Null } catch { $refused = $true }
    Assert $refused "accepted: $What"
}
function Get-Task { Get-ScheduledTask -TaskName orchardhand -ErrorAction SilentlyContinue }

Assert (-not (Get-Task)) 'an autostart is already installed for this user'
$record = Join-Path $env:LOCALAPPDATA 'Programs\orchardhand.install.json'
Assert (-not (Test-Path $record)) 'ohand is already installed for this user'
New-Item -ItemType Directory $tmp | Out-Null
try {
    & $install -Uninstall -InstallDir $dir      # nothing to remove yet
    & $install -From $Ohand -InstallDir $dir
    & $install -From $Ohand -InstallDir $dir    # again
    Assert (@(Get-ChildItem -Force $dir).Count -eq 1) 'left something behind'
    Assert (-not (Get-Task)) 'registered an autostart nobody asked for'

    Set-Content (Join-Path $tmp 'bad.exe') 'not a program'
    Assert-Refused { & $install -From (Join-Path $tmp 'bad.exe') -InstallDir $dir } 'a broken program'
    Assert-Refused { & $install -From $Ohand -InstallDir $dir -ServeArgs '--fake' } 'arguments without -Autostart'
    Assert-Refused { & $install -From $Ohand -InstallDir $dir -Autostart -ServeArgs '--no-such-option' } 'a wrong option'
    Assert (-not (Get-Task)) 'registered an autostart that cannot work'
    Assert ((Get-FileHash $Ohand).Hash -eq (Get-FileHash $bin).Hash) 'lost the old version'
    Assert (@(Get-ChildItem -Force $dir).Count -eq 1) 'left something behind'

    $other = Join-Path $tmp 'other'
    Assert-Refused { & $install -Uninstall -InstallDir $other } 'removing it from another folder'
    Assert-Refused { & $install -From $Ohand -InstallDir $other } 'a second copy'
    foreach ($relative in 'bin', '.\bin', '\bin', 'C:bin') {
        Assert-Refused { & $install -From $Ohand -InstallDir $relative } "the folder $relative"
    }

    # Replacing a program while it runs. Without Tailscale "serve" ends at once,
    # so hold the file open the way a running program does.
    $held = [IO.File]::Open($bin, 'Open', 'Read', 'Read, Delete')
    try { & $install -From $Ohand -InstallDir $dir } finally { $held.Close() }
    Assert ((Get-FileHash $Ohand).Hash -eq (Get-FileHash $bin).Hash) 'did not replace a program in use'

    $odd = 'C:\a "b" c\'
    & $install -From $Ohand -InstallDir $dir -Autostart -ServeArgs '--fake', '--pairing-file', $odd
    $task = Get-Task
    Assert ([bool] $task) 'autostart is not registered'
    Assert ($task.Principal.RunLevel -eq 'Limited') 'runs with administrator rights'
    Assert ($task.Actions[0].Execute -eq $bin) 'runs another program'
    Assert ($task.Actions[0].Arguments -eq '"serve" "--fake" "--pairing-file" "C:\a \"b\" c\\"') "arguments: $($task.Actions[0].Arguments)"
    & $install -From $Ohand -InstallDir $dir    # keeps the autostart
    Assert ([bool] (Get-Task)) 'an update lost the autostart'
    & $install -From $Ohand -InstallDir $dir -NoAutostart
    Assert (-not (Get-Task)) 'still registered'
    & $install -From $Ohand -InstallDir $dir -Autostart -ServeArgs '--fake'
    & $install -Uninstall -InstallDir $dir
    & $install -Uninstall -InstallDir $dir      # again
    Assert (-not (Get-Task)) 'still registered after uninstall'
    Assert (-not (Test-Path $dir)) 'uninstall left files'
    Assert (-not (Test-Path $record)) 'uninstall left its record'

    # Another task with the same name.
    $action = New-ScheduledTaskAction -Execute 'notepad.exe'
    Register-ScheduledTask -TaskName orchardhand -Action $action | Out-Null
    Assert-Refused { & $install -From $Ohand -InstallDir $dir -Autostart -ServeArgs '--fake' } 'a task it does not own'
    Assert (-not (Test-Path $dir)) 'installed only a part'
    & $install -From $Ohand -InstallDir $dir
    & $install -From $Ohand -NoAutostart        # it knows where
    & $install -Uninstall
    Assert (-not (Test-Path $dir)) 'did not find what it installed'
    Assert ((Get-Task).Actions[0].Execute -eq 'notepad.exe') 'touched a task it does not own'
    Unregister-ScheduledTask -TaskName orchardhand -Confirm:$false

    New-Item -ItemType Directory $dir | Out-Null
    Set-Content $bin 'someone else'
    Assert-Refused { & $install -Uninstall -InstallDir $dir } 'removing a file it does not own'
    Assert-Refused { & $install -From $Ohand -InstallDir $dir } 'replacing a file it does not own'
    Assert (Test-Path $bin) 'removed a file it does not own'
    Write-Output "ok: PowerShell $($PSVersionTable.PSVersion)"
} finally {
    if (Test-Path $record) { Remove-Item $record }
    if (Get-Task) { Unregister-ScheduledTask -TaskName orchardhand -Confirm:$false }
    Remove-Item -Recurse -Force $tmp
}
