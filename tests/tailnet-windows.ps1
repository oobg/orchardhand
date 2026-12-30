# Runs the real `ohand serve` on a stand-in Tailscale adapter. Uses a virtual
# network adapter of this computer or adds one, so it is meant for CI. Without
# any, it only checks that the server does not start, and warns.
param(
    [Parameter(Mandatory)] [string] $Ohand,
    # To try each way on a computer that has a virtual adapter.
    [ValidateSet('Any', 'New', 'None')] [string] $Adapter = 'Any'
)
$ErrorActionPreference = 'Stop'
$Ohand = (Resolve-Path $Ohand).Path
$ip = '100.101.102.103'
$url = "https://${ip}:17717/mcp"
$env:OHAND_STATE_DIR = Join-Path ([IO.Path]::GetTempPath()) "ohand-$([Guid]::NewGuid())"
$out = New-TemporaryFile
$err = New-TemporaryFile

if (Get-NetAdapter -Name 'Tailscale*') { throw 'this computer has a real Tailscale' }

function Start-Ohand([string[]] $More = @()) {
    $process = Start-Process $Ohand (@('serve', '--fake', '--port', '17717') + $More) -PassThru -NoNewWindow `
        -RedirectStandardOutput $out -RedirectStandardError $err
    $null = $process.Handle # or its exit code is lost
    $process
}

# Until it answers, which a slow computer can take a while for.
function Wait-Ohand($Process) {
    $until = (Get-Date).AddSeconds(30)
    while ($true) {
        if ($Process.HasExited) { throw "the server ended with $($Process.ExitCode): $(Get-Content $err -Raw)" }
        $answer = try {
            (Invoke-WebRequest $url -SkipHttpErrorCheck -SkipCertificateCheck -NoProxy -TimeoutSec 5).StatusCode
        } catch { "$_" }
        if ($answer -eq 401) { return }
        if ((Get-Date) -gt $until) { throw "the server did not answer within 30 seconds: $answer $(Get-Content $err -Raw)" }
        Start-Sleep -Milliseconds 200
    }
}

function Assert-Refused([string] $When, [string[]] $More = @()) {
    $process = Start-Ohand $More
    if (-not $process.WaitForExit(10000)) { $process.Kill(); throw "started $When" }
    $said = Get-Content $err -Raw
    if ($process.ExitCode -eq 0 -or $said -notmatch 'not started') { throw "wrong answer ${When}: $($process.ExitCode) $said" }
}

# Adds Windows' own loopback adapter, like the "Add legacy hardware" wizard, and
# returns the ID of the device.
function Add-Loopback {
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class Loopback {
    [StructLayout(LayoutKind.Sequential)]
    struct Device { public int Size; public Guid Class; public uint Instance; public IntPtr Reserved; }

    [DllImport("setupapi.dll", SetLastError = true)]
    static extern IntPtr SetupDiCreateDeviceInfoList(ref Guid type, IntPtr window);
    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool SetupDiCreateDeviceInfoW(IntPtr set, string name, ref Guid type, string description, IntPtr window, uint flags, ref Device device);
    [DllImport("setupapi.dll", SetLastError = true)]
    static extern bool SetupDiSetDeviceRegistryPropertyW(IntPtr set, ref Device device, uint property, byte[] value, int size);
    [DllImport("setupapi.dll", SetLastError = true)]
    static extern bool SetupDiCallClassInstaller(uint function, IntPtr set, ref Device device);
    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool SetupDiGetDeviceInstanceIdW(IntPtr set, ref Device device, StringBuilder id, int size, IntPtr needed);
    [DllImport("setupapi.dll")]
    static extern bool SetupDiDestroyDeviceInfoList(IntPtr set);
    [DllImport("newdev.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool UpdateDriverForPlugAndPlayDevicesW(IntPtr window, string hardware, string inf, uint flags, out bool reboot);

    static void Check(bool ok) { if (!ok) throw new Win32Exception(Marshal.GetLastWin32Error()); }

    public static string Add(string inf) {
        var net = new Guid("4d36e972-e325-11ce-bfc1-08002be10318");
        IntPtr set = SetupDiCreateDeviceInfoList(ref net, IntPtr.Zero);
        Check(set != new IntPtr(-1));
        try {
            var device = new Device { Size = Marshal.SizeOf(typeof(Device)) };
            Check(SetupDiCreateDeviceInfoW(set, "Net", ref net, null, IntPtr.Zero, 1 /* DICD_GENERATE_ID */, ref device));
            byte[] hardware = Encoding.Unicode.GetBytes("*MSLOOP\0\0");
            Check(SetupDiSetDeviceRegistryPropertyW(set, ref device, 1 /* SPDRP_HARDWAREID */, hardware, hardware.Length));
            Check(SetupDiCallClassInstaller(0x19 /* DIF_REGISTERDEVICE */, set, ref device));
            var id = new StringBuilder(256);
            Check(SetupDiGetDeviceInstanceIdW(set, ref device, id, id.Capacity, IntPtr.Zero));
            bool reboot;
            Check(UpdateDriverForPlugAndPlayDevicesW(IntPtr.Zero, "*MSLOOP", inf, 1 /* INSTALLFLAG_FORCE */, out reboot));
            return id.ToString();
        } finally { SetupDiDestroyDeviceInfoList(set); }
    }
}
'@
    [Loopback]::Add("$env:windir\INF\netloop.inf")
}

# These need no adapter.
Assert-Refused 'without Tailscale'
$own = @(Get-NetIPAddress -AddressFamily IPv4).IPAddress
foreach ($other in @('0.0.0.0', '127.0.0.1', $ip) + $own | Select-Object -Unique) {
    Assert-Refused "on $other" '--address', $other
}
Write-Output 'ok: does not start without Tailscale'

$virtual = $null
$added = $null
if ($Adapter -eq 'Any') {
    $virtual = Get-NetAdapter -IncludeHidden | Where-Object Name -Like 'vEthernet*' | Select-Object -First 1
}
if (-not $virtual -and $Adapter -ne 'None') {
    try {
        $added = Add-Loopback
        foreach ($try in 1..20) {
            $virtual = Get-NetAdapter | Where-Object PnPDeviceID -EQ $added
            if ($virtual) { break }
            Start-Sleep 1
        }
    } catch { Write-Output "could not add a loopback adapter: $_" }
}
if (-not $virtual) {
    Get-NetAdapter -IncludeHidden | Out-String
    if ($added) { pnputil /remove-device $added }
    Write-Output '::warning title=Skipped::No virtual network adapter, so ohand serve was not tried on a stand-in tailnet'
    exit 0
}
$name = $virtual.Name
Write-Output "uses $name ($($virtual.InterfaceDescription))"
$server = $null
try {
    New-NetIPAddress -InterfaceIndex $virtual.ifIndex -IPAddress $ip -PrefixLength 32 | Out-Null
    # Windows first checks that nobody else has the address.
    $until = (Get-Date).AddSeconds(30)
    while ("$((Get-NetIPAddress -IPAddress $ip -ErrorAction Ignore).AddressState)" -ne 'Preferred') {
        if ((Get-Date) -gt $until) { throw "Windows did not take the address: $(Get-NetIPAddress -IPAddress $ip | Out-String)" }
        Start-Sleep -Milliseconds 200
    }
    # Other VPNs use the same range, so the name of the adapter counts too.
    Assert-Refused "on an adapter called $name"
    Rename-NetAdapter -Name $name -NewName Tailscale
    $server = Start-Ohand
    Wait-Ohand $server
    & 'C:\Program Files\Git\bin\bash.exe' tests/invited.sh ($Ohand -replace '\\', '/') $url
    if ($LASTEXITCODE -ne 0) { throw 'an invited agent could not connect' }
    $token = & 'C:\Program Files\Git\bin\bash.exe' tests/connect.sh ($Ohand -replace '\\', '/') $url
    if ($LASTEXITCODE -ne 0 -or -not $token) { throw 'could not connect' }
    # PowerShell itself, or rather .NET.
    $file = Join-Path ([IO.Path]::GetTempPath()) "ohand-ca-$([Guid]::NewGuid()).pem"
    & $Ohand certificate save $file
    $trust = [Security.Cryptography.X509Certificates.X509ChainPolicy]::new()
    $trust.TrustMode = 'CustomRootTrust'
    $null = $trust.CustomTrustStore.Add([Security.Cryptography.X509Certificates.X509Certificate2]::new($file))
    $trust.RevocationMode = 'NoCheck' # the certificate names no list of revoked ones
    Remove-Item $file
    foreach ($policy in $trust, $null) {
        $handler = [Net.Http.SocketsHttpHandler]::new()
        $handler.UseProxy = $false
        if ($policy) { $handler.SslOptions.CertificateChainPolicy = $policy }
        $client = [Net.Http.HttpClient]::new($handler)
        $answer = try { [int] $client.GetAsync($url).GetAwaiter().GetResult().StatusCode } catch { "$($_.Exception.GetBaseException())" }
        $client.Dispose()
        if ($policy -and $answer -ne 401) { throw "PowerShell got $answer" }
        if (-not $policy -and $answer -notmatch 'certificate') { throw "PowerShell without the certificate got $answer" }
    }
    Write-Output "ok: PowerShell $($PSVersionTable.PSVersion)"
    # connect.sh checked the certificate. Invoke-WebRequest cannot be told to trust just one.
    function Call([hashtable] $Extra = @{}) {
        $body = '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"iphone_open_app","arguments":{"app":"com.example.app"}}}'
        $headers = @{ Authorization = "Bearer $token"; Accept = 'application/json, text/event-stream' } + $Extra
        Invoke-WebRequest $url -Method Post -Body $body -ContentType application/json -Headers $headers `
            -SkipHttpErrorCheck -SkipCertificateCheck -NoProxy -TimeoutSec 10
    }
    $good = Call
    $text = if ($good.Content -is [byte[]]) { [Text.Encoding]::UTF8.GetString($good.Content) } else { $good.Content }
    if ($text -notmatch '"outcome":"sent"') { throw "a tailnet request did not work: $($good.StatusCode) $text" }
    if ((Invoke-WebRequest $url -Method Post -SkipHttpErrorCheck -SkipCertificateCheck -NoProxy).StatusCode -ne 401) { throw 'let someone in without a login' }
    if ("$(& $Ohand take)" -notmatch 'nothing is held down') { throw 'taking control was not confirmed' }
    if ((Call).Content -notmatch 'not_sent' -and [Text.Encoding]::UTF8.GetString((Call).Content) -notmatch 'not_sent') { throw 'worked while the owner had control' }
    'y' | & $Ohand give
    if ($LASTEXITCODE -eq 0) { throw 'expected a terminal confirmation' }
    if ((Call @{ Host = 'evil.example' }).StatusCode -ne 403) { throw 'accepted a wrong Host' }
    if ((Call @{ Origin = 'http://evil.example' }).StatusCode -ne 403) { throw 'accepted a wrong Origin' }
    & $Ohand disconnect --all
    if ((Call).StatusCode -ne 401) { throw 'worked after disconnecting' }
    $listening = @(Get-NetTCPConnection -State Listen -LocalPort 17717).LocalAddress
    if ("$listening" -ne $ip) { throw "listens on $listening" }
    Write-Output 'ok: tailnet only'
} finally {
    if ($server -and -not $server.HasExited) { $server.Kill() }
    Remove-NetIPAddress -IPAddress $ip -Confirm:$false -ErrorAction Continue
    if ($added) { pnputil /remove-device $added }
    else { Get-NetAdapter -Name Tailscale -ErrorAction Ignore | Rename-NetAdapter -NewName $name }
}
exit 0
