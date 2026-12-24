# MCP server and installation

`ohand serve` is a long-running MCP server that lets AI agents control the iPhone. It runs on macOS, Linux and Windows.

> Every agent needs your approval. See [Login and access control](access.md) for connecting, permissions, protected
> apps and pausing.

## Start

```sh
ohand serve --fake                               # try it with a pretend iPhone
ohand pair ~/iphone.plist                        # once, over the cable
ohand serve --host <iPhone Tailscale IP> --pairing-file ~/iphone.plist
```

It prints `http://<Tailscale IP>:7717/mcp`. Add this address to your agent as a Streamable HTTP server. When the agent
opens the approval page, run `ohand connect` and enter the code.

- `--allow-host my-mac.example.ts.net` also accepts this computer's MagicDNS name.
- The server reaches the iPhone over Tailscale only. The cable and the runner work with the other commands, not here.
- **Starting the server connects to the iPhone at once and restores its developer image if it is missing.**
- It keeps the connection open and reconnects by itself. After the iPhone restarts, unlock it once.
- On Windows the firewall can block incoming connections. Allowing them needs administrator rights.

## Who can connect

A request is checked in this order.

1. **The address it arrives on.** The server listens on one Tailscale address of this computer. It refuses `0.0.0.0`,
   `::`, LAN addresses and `127.0.0.1`, does not start without Tailscale, and stops about 15 seconds after the address
   is gone.
2. **The address it comes from.** Connections from outside the Tailscale ranges are closed before any HTTP is read. Only
   the range is checked, so another network that also uses 100.64.0.0/10 is not filtered here.
3. **Host and Origin.** Only the listening address and the names from `--allow-host` are accepted, with the right port.
   This stops malicious web pages.
4. **Login and permission.** See [Login and access control](access.md).

Carriers and other VPNs use 100.64.0.0/10 too, so the network interface is checked as well. On Linux and Windows its
name must start with `tailscale`. On macOS it must also have a Tailscale IPv6 address. The server does not start if you
renamed the interface or turned off Tailscale's IPv6 on macOS. Userspace networking, which is common in containers, is
not supported.

## Tools

| Tool | What it does |
| --- | --- |
| `iphone_status` | says whether the iPhone can be controlled |
| `iphone_screenshot` | takes a picture and gives it a number, the capture |
| `iphone_tap` | taps, double-taps or presses for one second |
| `iphone_scroll` | scrolls up or down by about a third of the screen |
| `iphone_open_app` | opens an app by its bundle ID |
| `iphone_enter_text` | types Korean, English, digits and symbols with a keyboard |

Tap, scroll and text name the capture the agent decided on. It must be the agent's newest one, less than 60 seconds old,
and the same app must still be in front. Most actions answer with a new capture. `iphone_tap` with `"show": false` skips
it, and the old capture stays valid for the next tap.

An action reports its `outcome`.

| Value | Meaning | Safe to try again |
| --- | --- | --- |
| `sent` | handed to the iPhone, which does not confirm the effect. Look at the screen | - |
| `not_sent` | nothing happened on the iPhone | yes |
| `unknown` | it may have happened, for example because the connection was lost or you paused | look first |

The server never repeats an action by itself and runs one request at a time. If the agent leaves, a waiting request is
dropped and a started one is finished. If you pause, disconnect the agent or stop the server, a started action stops and
the finger or key is lifted.

Reading the screen as text and turning the screen off are not available here yet.

## Install

There is no release yet. Build from the repository, which needs Rust, or pass a built file with `--from`. CI uploads
files for the three systems as `ohand-*`.

```sh
scripts/install.sh                          # build and install, or update
scripts/install.sh --from ./ohand
scripts/install.sh --autostart -- --host <iPhone Tailscale IP> --pairing-file ~/iphone.plist
scripts/install.sh --no-autostart
scripts/install.sh --uninstall
```

```powershell
scripts\install.ps1
scripts\install.ps1 -From .\ohand.exe -Autostart -ServeArgs '--host','<iPhone Tailscale IP>','--pairing-file','C:\Users\me\iphone.plist'
scripts\install.ps1 -NoAutostart
scripts\install.ps1 -Uninstall
```

- It installs for your user only: `~/.local/bin` on macOS and Linux, `%LOCALAPPDATA%\Programs\orchardhand` on Windows. It
  needs no administrator rights and does not change PATH.
- Autostart runs `ohand serve` with the given arguments when you log in. It does not see environment variables such as
  `OHAND_HOST`, so give every value as an argument.
- Running it again updates `ohand` and keeps the autostart. If that fails, the old version stays.
- Without Tailscale, macOS and Linux try again every 30 seconds, Windows every 5 minutes.
- On a Linux server, `loginctl enable-linger` keeps it running after you log out. The script does not do this for you.
- On Windows the `ohand serve` window stays visible. If you close it, the server starts again within 5 minutes. Use
  `-NoAutostart` to turn it off.
- Uninstalling keeps pairing files, the developer image, and [connections and the activity
  log](access.md#where-it-is-stored).
