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
$err = New-TemporaryFile
$server = $null
try {
    Start-Sleep 5 # Windows first checks that nobody else has the address
    $server = Start-Process $Ohand 'serve', '--fake', '--port', '17717' -PassThru -NoNewWindow `
        -RedirectStandardOutput $out -RedirectStandardError $err
    Start-Sleep 2
    if ($server.HasExited) { throw "the server did not start: $(Get-Content $err)" }
    function Call([hashtable] $Extra = @{}) {
        $body = '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"iphone_lock","arguments":{}}}'
        $headers = @{ Accept = 'application/json, text/event-stream' } + $Extra
        Invoke-WebRequest $url -Method Post -Body $body -ContentType application/json -Headers $headers `
            -SkipHttpErrorCheck -NoProxy -TimeoutSec 10
    }
    $good = Call
    $text = if ($good.Content -is [byte[]]) { [Text.Encoding]::UTF8.GetString($good.Content) } else { $good.Content }
    if ($text -notmatch '"outcome":"sent"') { throw "a tailnet request did not work: $($good.StatusCode) $text" }
    if ((Call @{ Host = 'evil.example' }).StatusCode -ne 403) { throw 'accepted a wrong Host' }
    if ((Call @{ Origin = 'http://evil.example' }).StatusCode -ne 403) { throw 'accepted a wrong Origin' }
    $listening = @(Get-NetTCPConnection -State Listen -LocalPort 17717).LocalAddress
    if ("$listening" -ne $ip) { throw "listens on $listening" }
    Write-Output 'ok: tailnet only'
} finally {
    if ($server -and -not $server.HasExited) { $server.Kill() }
    Remove-NetIPAddress -IPAddress $ip -Confirm:$false
    Rename-NetAdapter -Name Tailscale -NewName $name
}
