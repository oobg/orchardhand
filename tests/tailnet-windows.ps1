# Runs the real `ohand serve` on a stand-in Tailscale adapter. Renames a virtual
# network adapter of this computer, so it is meant for CI.
param([Parameter(Mandatory)] [string] $Ohand)
$ErrorActionPreference = 'Stop'
$Ohand = (Resolve-Path $Ohand).Path
$ip = '100.101.102.103'
$url = "http://${ip}:17717/mcp"

if (Get-NetAdapter -Name 'Tailscale*') { throw 'this computer has a real Tailscale' }
$adapter = Get-NetAdapter -IncludeHidden | Where-Object Name -Like 'vEthernet*' | Select-Object -First 1
if (-not $adapter) { Get-NetAdapter -IncludeHidden | Out-String; throw 'there is no virtual adapter to use' }
$name = $adapter.Name
Rename-NetAdapter -Name $name -NewName Tailscale
New-NetIPAddress -InterfaceIndex $adapter.ifIndex -IPAddress $ip -PrefixLength 32 | Out-Null
$out = New-TemporaryFile
$env:OHAND_STATE_DIR = Join-Path ([IO.Path]::GetTempPath()) "ohand-$([Guid]::NewGuid())"
$err = New-TemporaryFile
$server = $null
try {
    Start-Sleep 5 # Windows first checks that nobody else has the address
    $server = Start-Process $Ohand 'serve', '--fake', '--port', '17717' -PassThru -NoNewWindow `
        -RedirectStandardOutput $out -RedirectStandardError $err
    Start-Sleep 2
    if ($server.HasExited) { throw "the server did not start: $(Get-Content $err)" }
    $token = & 'C:\Program Files\Git\bin\bash.exe' tests/connect.sh ($Ohand -replace '\\', '/') $url
    if ($LASTEXITCODE -ne 0 -or -not $token) { throw 'could not connect' }
    function Call([hashtable] $Extra = @{}) {
        $body = '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"iphone_open_app","arguments":{"app":"com.example.app"}}}'
        $headers = @{ Authorization = "Bearer $token"; Accept = 'application/json, text/event-stream' } + $Extra
        Invoke-WebRequest $url -Method Post -Body $body -ContentType application/json -Headers $headers `
            -SkipHttpErrorCheck -NoProxy -TimeoutSec 10
    }
    $good = Call
    $text = if ($good.Content -is [byte[]]) { [Text.Encoding]::UTF8.GetString($good.Content) } else { $good.Content }
    if ($text -notmatch '"outcome":"sent"') { throw "a tailnet request did not work: $($good.StatusCode) $text" }
    if ((Invoke-WebRequest $url -Method Post -SkipHttpErrorCheck -NoProxy).StatusCode -ne 401) { throw 'let someone in without a login' }
    if ("$(& $Ohand take)" -notmatch 'nothing is held down') { throw 'taking control was not confirmed' }
    if ((Call).Content -notmatch 'not_sent' -and [Text.Encoding]::UTF8.GetString((Call).Content) -notmatch 'not_sent') { throw 'worked while the owner had control' }
    & $Ohand give
    if ((Call @{ Host = 'evil.example' }).StatusCode -ne 403) { throw 'accepted a wrong Host' }
    if ((Call @{ Origin = 'http://evil.example' }).StatusCode -ne 403) { throw 'accepted a wrong Origin' }
    & $Ohand disconnect --all
    if ((Call).StatusCode -ne 401) { throw 'worked after disconnecting' }
    $listening = @(Get-NetTCPConnection -State Listen -LocalPort 17717).LocalAddress
    if ("$listening" -ne $ip) { throw "listens on $listening" }
    Write-Output 'ok: tailnet only'
} finally {
    if ($server -and -not $server.HasExited) { $server.Kill() }
    Remove-NetIPAddress -IPAddress $ip -Confirm:$false
    Rename-NetAdapter -Name Tailscale -NewName $name
}
