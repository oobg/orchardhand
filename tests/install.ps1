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

    # As `ohand update` does it. The old version runs until the end, and puts itself back.
    & $install -Check -Replaces $bin
    Assert-Refused { & $install -Check -Replaces $Ohand } 'a program that it did not install'
    Assert-Refused { & $install -HasAutostart } 'an autostart that is not there'
    Add-Type -Namespace Test -Name Kernel -MemberDefinition @'
[DllImport("kernel32", CharSet = CharSet.Unicode)] public static extern IntPtr LoadLibraryEx(string file, IntPtr none, uint how);
[DllImport("kernel32")] public static extern bool FreeLibrary(IntPtr library);
'@
    $runs = [Test.Kernel]::LoadLibraryEx($bin, [IntPtr]::Zero, 0x20) # like a program that runs
    Assert ($runs -ne [IntPtr]::Zero) 'could not hold the program'
    & $install -NoSetup -Replaces $bin -From $Ohand
    & $install -NoSetup -Replaces $bin -From $Ohand
    Assert ((Get-FileHash $Ohand).Hash -eq (Get-FileHash $bin).Hash) 'did not put it back'
    [Test.Kernel]::FreeLibrary($runs) | Out-Null
    & $install -From $Ohand -InstallDir $dir
    Assert (@(Get-ChildItem -Force $dir).Count -eq 1) 'left an old version behind'

    # The record cannot get its place once the program has.
    $newer = Join-Path $tmp 'newer.exe'
    [IO.File]::WriteAllBytes($newer, [IO.File]::ReadAllBytes($Ohand) + [byte[]] (0))
    $held = [IO.File]::Open($record, 'Open', 'Read', 'Read')
    try { Assert-Refused { & $install -From $newer -InstallDir $dir } 'a program that it cannot record' } finally { $held.Close() }
    Assert ((Get-FileHash $Ohand).Hash -eq (Get-FileHash $bin).Hash) 'did not put it back without a record'
    Assert (@(Get-ChildItem -Force $dir).Count -eq 1) 'left something behind without a record'
    & $install -Check -Replaces $bin

    $odd = 'C:\a "b" c\'
    & $install -From $Ohand -InstallDir $dir -Autostart -ServeArgs '--fake', '--pairing-file', $odd
    $task = Get-Task
    Assert ([bool] $task) 'autostart is not registered'
    & $install -HasAutostart
    Assert ($task.Principal.RunLevel -eq 'Limited') 'runs with administrator rights'
    Assert ($task.Actions[0].Execute -eq $bin) 'runs another program'
    Assert ($task.Actions[0].Arguments -eq '"serve" "--fake" "--pairing-file" "C:\a \"b\" c\\"') "arguments: $($task.Actions[0].Arguments)"
    & $install -From $Ohand -InstallDir $dir    # keeps the autostart
    Assert ([bool] (Get-Task)) 'an update lost the autostart'
    & $install -From $Ohand -InstallDir $dir -Autostart    # keeps its arguments
    Assert ((Get-Task).Actions[0].Arguments -eq $task.Actions[0].Arguments) 'changed the arguments'
    & $install -RemoveAutostart
    Assert (-not (Get-Task)) 'still registered'
    Assert (Test-Path $bin) 'removed the program too'
    & $install -RemoveAutostart                 # again
    & $install -From $Ohand -InstallDir $dir -Autostart -ServeArgs '--fake'
    & $install -From $Ohand -InstallDir $dir -NoAutostart
    Assert (-not (Get-Task)) 'still registered'
    & $install -From $Ohand -InstallDir $dir -Autostart -ServeArgs '--fake'
    # An update goes on where others can change the folder, but says so.
    $said = @(& $install -Check -From $Ohand -InstallDir $dir 3>&1) -join "`n"
    Assert ($said -notlike '*other users can change*') "warned about a safe folder: $said"
    & icacls $dir /grant '*S-1-1-0:(OI)(CI)M' | Out-Null
    foreach ($check in $true, $false) {
        $said = @(& $install -Check:$check -From $Ohand -InstallDir $dir 3>&1) -join "`n"
        Assert ($said -like '*other users can change*') "no warning, -Check is $check`: $said"
    }
    Assert ([bool] (Get-Task)) 'the update lost the autostart'
    & $install -Uninstall -InstallDir $dir
    & $install -Uninstall -InstallDir $dir      # again
    Assert (-not (Get-Task)) 'still registered after uninstall'
    Assert (-not (Test-Path $dir)) 'uninstall left files'
    Assert (-not (Test-Path $record)) 'uninstall left its record'

    # Another task with the same name.
    $action = New-ScheduledTaskAction -Execute 'notepad.exe'
    Register-ScheduledTask -TaskName orchardhand -Action $action | Out-Null
    Assert-Refused { & $install -From $Ohand -InstallDir $dir -Autostart -ServeArgs '--fake' } 'a task it does not own'
    Assert-Refused { & $install -RemoveAutostart } 'removing a task it does not own'
    & $install -Check -From $Ohand -InstallDir $dir
    Assert (-not (Test-Path $dir)) 'installed only a part'
    & $install -From $Ohand -InstallDir $dir
    & $install -From $Ohand -NoAutostart        # it knows where
    & $install -Uninstall
    Assert (-not (Test-Path $dir)) 'did not find what it installed'
    Assert ((Get-Task).Actions[0].Execute -eq 'notepad.exe') 'touched a task it does not own'
    Unregister-ScheduledTask -TaskName orchardhand -Confirm:$false

    # In a folder of the user that is in PATH already.
    $before = $env:USERPROFILE, $env:Path
    try {
        $env:USERPROFILE = Join-Path $tmp 'user'
        $usual = Join-Path $env:USERPROFILE '.cargo\bin'
        New-Item -ItemType Directory $usual | Out-Null
        $env:Path = "$usual\;$env:Path"
        $said = (& $install -From $Ohand) -join "`n"
        Assert (Test-Path "$usual\ohand.exe") 'did not use a folder in PATH'
        Assert ($said -notlike '*to run it by name*') 'it is in PATH already'
        & $install -Uninstall
        Assert (Test-Path $usual) 'removed a folder it does not own'
        # Not where everyone could put another program.
        & icacls $usual /grant '*S-1-1-0:(OI)(CI)M' | Out-Null
        & $install -From $Ohand | Out-Null
        Assert (-not (Test-Path "$usual\ohand.exe")) 'used a folder that everyone can change'
        & $install -Uninstall
        # Nor where everyone could replace the folder itself.
        & icacls $usual /remove '*S-1-1-0' | Out-Null
        $above = Split-Path -Parent $usual
        & icacls $above /grant '*S-1-1-0:(DC)' | Out-Null
        & $install -From $Ohand | Out-Null
        Assert (-not (Test-Path "$usual\ohand.exe")) 'used a folder that everyone can replace'
        & $install -Uninstall
        & icacls $above /remove '*S-1-1-0' | Out-Null
        & $install -From $Ohand | Out-Null
        Assert (Test-Path "$usual\ohand.exe") 'did not use a folder that is safe again'
        & $install -Uninstall
    } finally { $env:USERPROFILE, $env:Path = $before }

    # Nothing starts by itself from such a folder, whoever chose it.
    function Assert-Shared([string] $Folder, [string] $What) {
        $why = ''
        try { & $install -Check -Autostart -From $Ohand -InstallDir $Folder | Out-Null } catch { $why = "$_" }
        Assert ($why -like 'Other users can change*') "$What`: $why"
    }
    $far = Join-Path $tmp 'far'
    $link = Join-Path $tmp 'link'
    New-Item -ItemType Directory "$far\bin" | Out-Null
    New-Item -ItemType Junction -Path $link -Value "$far\bin" | Out-Null
    & $install -Check -Autostart -From $Ohand -InstallDir $link
    & icacls $far /grant '*S-1-1-0:(DC)' | Out-Null
    Assert-Shared "$far\bin" 'a folder above'
    Assert-Shared $link 'a link'
    & icacls $far /remove '*S-1-1-0' | Out-Null
    & $install -Check -Autostart -From $Ohand -InstallDir $link
    # Only administrators can give a folder to someone else, here to the guests.
    & icacls "$far\bin" /setowner '*S-1-5-32-546' | Out-Null
    if ($LASTEXITCODE -eq 0) { Assert-Shared "$far\bin" 'the folder of someone else' }
    [IO.Directory]::Delete($link)

    # The line to copy is one that PowerShell can read.
    $said = @(& $install -From $Ohand -InstallDir "$tmp\it's here")
    Assert ($said[-1] -like "*SetEnvironmentVariable*it''s here*") "no line to copy: $($said[-1])"
    [scriptblock]::Create($said[-1]) | Out-Null
    & $install -Uninstall

    # From a release, here a folder.
    $release = Join-Path $tmp 'a release'
    $zip = Join-Path $release 'ohand-x86_64-pc-windows-msvc.zip'
    New-Item -ItemType Directory $release, "$tmp\packed" | Out-Null
    Copy-Item $Ohand "$tmp\packed\ohand.exe"
    Compress-Archive -Path "$tmp\packed\*" -DestinationPath $zip
    $env:OHAND_DOWNLOADS = $release
    Assert-Refused { & $install -Download -InstallDir $dir } 'a release without checksums'
    "$((Get-FileHash $zip).Hash.ToLower())  $(Split-Path -Leaf $zip)" | Set-Content -Encoding ascii "$release\SHA256SUMS"
    & $install -Download -InstallDir $dir
    Assert ((Get-FileHash $Ohand).Hash -eq (Get-FileHash $bin).Hash) 'installed something else'
    & $install -Uninstall
    # Without a checkout around it, the script needs no option for that.
    $alone = [scriptblock]::Create((Get-Content -Raw $install))
    & $alone -InstallDir $dir
    Assert (Test-Path $bin) 'did not download by itself'
    & $alone -Uninstall
    Add-Content $zip 'x'
    Assert-Refused { & $install -Download -InstallDir $dir } 'a wrong checksum'
    Assert-Refused { & $install -Download -From $Ohand -InstallDir $dir } 'two sources'
    foreach ($from in 'http://a.example', 'downloads') {
        $env:OHAND_DOWNLOADS = $from
        Assert-Refused { & $install -Download -InstallDir $dir } "downloads from $from"
    }
    Assert (-not (Test-Path $dir)) 'installed something that was not checked'
    Remove-Item Env:OHAND_DOWNLOADS

    # From a checkout, here with a cargo that has built already. An older file is where
    # cargo puts it without a target.
    $checkout = Join-Path $tmp 'a checkout'
    $made = Join-Path $checkout 'target\some-target\release'
    $tools = Join-Path $tmp 'cargo'
    New-Item -ItemType Directory "$checkout\scripts", "$checkout\target\release", $made, $tools | Out-Null
    Copy-Item $install "$checkout\scripts"
    Set-Content "$checkout\Cargo.toml" 'name = "orchardhand"'
    Set-Content "$checkout\target\release\ohand.exe" 'an old one'
    Copy-Item $Ohand "$made\ohand.exe"
    Set-Content -Encoding ascii "$tools\cargo.cmd" '@type "%~dp0said.json"'
    $path = $env:Path
    try {
        $env:Path = "$tools;$path"
        $artifact = @{ reason = 'compiler-artifact'; executable = "$made\ohand.exe" } | ConvertTo-Json -Compress
        $end = '{"reason":"build-finished","success":true}'
        Set-Content "$tools\said.json" '{"reason":"compiler-artifact","executable":null}', $artifact, $end
        & "$checkout\scripts\install.ps1" -NoSetup -InstallDir $dir
        Assert ((Get-FileHash $Ohand).Hash -eq (Get-FileHash $bin).Hash) 'did not install what was just built'
        & $install -Uninstall
        Set-Content "$tools\said.json" $end
        Assert-Refused { & "$checkout\scripts\install.ps1" -NoSetup -InstallDir $dir } 'a build without a program'
    } finally { $env:Path = $path }
    Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue

    New-Item -ItemType Directory $dir | Out-Null
    Set-Content $bin 'someone else'
    Assert-Refused { & $install -Uninstall -InstallDir $dir } 'removing a file it does not own'
    Assert-Refused { & $install -From $Ohand -InstallDir $dir } 'replacing a file it does not own'
    Assert-Refused { & $install -Check -Autostart -From $Ohand -InstallDir $dir } 'looking at a file it does not own'
    Assert (Test-Path $bin) 'removed a file it does not own'
    Write-Output "ok: PowerShell $($PSVersionTable.PSVersion)"
} finally {
    Remove-Item Env:OHAND_DOWNLOADS -ErrorAction SilentlyContinue
    if (Test-Path $record) { Remove-Item $record }
    if (Get-Task) { Unregister-ScheduledTask -TaskName orchardhand -Confirm:$false }
    Remove-Item -Recurse -Force $tmp
}
