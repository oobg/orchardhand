# Access and authentication

## The state now

`ohand serve` only accepts agents that you invited or approved. A runner has no authentication.

| Way | Who can control the iPhone |
| --- | --- |
| A. Native | Computers paired with the iPhone, or anyone with a file made by `ohand pair` |
| B. Runner | **Everyone** who can reach the address that the runner listens on |
| `ohand serve` | [Agents that the user of this computer invited or approved](access.md) |

What `ohand serve` stops and what it does not stop is in the [server page](serve.md).

## Risks of a runner (B)

The HTTP server of WebDriverAgent has neither authentication nor encryption. We found this in the source of the version we use (v16.15.3, `FBWebServer.m`):

- Without `USE_IP` it listens on every network. Every device on the same Wi-Fi and in the tailnet can see the screen and tap.
- It sends `Access-Control-Allow-Origin: *`. When a browser on a device that can reach it opens a malicious site, that site can read the screen.
- The screen video (MJPEG, port 9100 by default) goes out on the same address without authentication too.

So we [change](../runner/tailscale-only.patch) the runner before we build it.

- Without `USE_IP` it only listens on the Tailscale address of a VPN interface. This is the case when it is opened from the Home Screen. When Tailscale is off, it only listens on `127.0.0.1`.
- Carriers can use addresses from the same range as Tailscale (100.64.0.0/10). So it checks for a VPN interface too, not only the range.
- When the other side's address is neither in the Tailscale range nor `127.0.0.1`, it hangs up at once.

These are results from an iOS 26.5 simulator. A real iPhone and a cellular address have not been checked.

| How the runner was started | Tailscale address | LAN address | 127.0.0.1 |
| --- | --- | --- | --- |
| Without environment variables | Answers | Refused | Refused |
| Opened on the LAN address on purpose | Refused | Closed right after connecting | Refused |
| Opened on `127.0.0.1` | Refused | Refused | Answers |

Another WebDriverAgent that you signed yourself does not have this protection. Use one built by `scripts/install-runner-macos.sh` or by the CI of this repository.

`ohand start` does the following:

- The default is `127.0.0.1`, also for the port of the screen video. Nothing on the network can connect, and for now `ohand` cannot either. It has no USB port forwarding yet, so you need a separate tool such as `iproxy`.
- For wireless use, give the iPhone's Tailscale address with `--bind`. `0.0.0.0` and `::`, which mean every network, are refused.
- In Tailscale's access rules, let only the computer that controls the iPhone reach its ports 8100 and 9100.

```jsonc
// An example. Change the tags and names to those of your tailnet.
{ "grants": [{ "src": ["tag:ohand-pc"], "dst": ["tag:ohand-phone"], "ip": ["tcp:8100", "tcp:9100"] }] }
```

This rule does not help when another rule allows more. Tailscale encrypts the way through the network, but it does not stop other programs on an allowed computer from connecting. Never open a runner through Funnel.

## The pairing file (A)

Whoever has a file made by `ohand pair` can connect to the iPhone and control it. Treat it like a password. On macOS and Linux it is saved so that only the current user can read it. On Windows the permissions of the folder count. Do not put it in a repository.

Only while pairing without a cable, this computer announces itself as `orchardhand` on the same Wi-Fi and accepts connections. It does not announce the computer's name. It accepts one iPhone at a time, and the 6-digit number has to be typed on the iPhone. `ohand pair` closes after a success, a cancel on the iPhone, three wrong numbers or 5 minutes. An iPhone that is there by then may still finish. When pairing fails, no file is made.

`ohand setup` in a terminal keeps this open until an iPhone is paired or you stop it. After three wrong numbers it pauses for 30 seconds, and twice as long each time after that. After five pauses it closes when the numbers are wrong again, and only goes on if you press Return. Without a terminal it does not go on, and accepts no new connection after 5 minutes.

## Downloading the developer image (A)

When the iPhone has no developer image, `ohand` downloads and mounts it without asking. Two things leave the computer:

- The image comes from [doronz88/DeveloperDiskImage](https://github.com/doronz88/DeveloperDiskImage), a public mirror on GitHub. A file with another SHA-256 than the one written in `ohand` is not used.
- When the iPhone has no saved signature, its chip identifier goes to Apple to get one. idevice sends this request over **HTTP without encryption**, so someone on the same network can see the identifier. If the answer is changed on the way, the iPhone still checks Apple's signature.

## Next steps

Agents should only connect to the gateway (`ohand serve`). These parts do not exist yet:

1. Signed requests to the runner, to stop connections that go around the gateway. [iCTRL](https://github.com/OpenMinis/iCTRL) (Apache-2.0) does this.
2. Opening it to the internet (Funnel). If this ever happens, only for the gateway.

Text on the screen is input that cannot be trusted. A message or a web page can give orders to an agent, so a person has to confirm messages, payments and account changes.
