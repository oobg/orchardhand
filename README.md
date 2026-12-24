<p align="center">
  <img src="assets/logo.png" alt="orchardhand logo" width="180">
</p>

<h1 align="center">orchardhand</h1>

<p align="center">Give your AI agent a real iPhone. Let it see, tap, and type.</p>

> **Status:** early experiment, tried on one iPhone (iOS 27.2.1) from a Mac. Without a cable, `ohand` can
> take screenshots, tap and open apps over Tailscale. Known problems: some taps are lost, `type` needs someone
> to allow each paste on the phone, and every command makes a new connection, which iOS **refuses on cellular**.
> After the iPhone restarts, `ohand` restores the developer image, which has worked once. The runner has not been tried
> on a real iPhone.
> `ohand serve`, the MCP server, has only been tried with a pretend iPhone. On a real one it blocks everything but
> the status, because it cannot tell yet whether a [protected app](docs/access.md#protected-apps) is in front.
> See [what is and is not verified](docs/feasibility.md) (Korean).

## Goals

- iOS 27 or later.
- Control it from Windows, Linux or macOS. You should not need a Mac or Xcode to use it.
- Works without a paid Apple developer account.

## How it works

`ohand` has two ways to reach an iPhone, behind the same commands:

- **Native** uses the developer services built into iOS 27. Nothing is installed on the phone.
- **Runner** talks to a [WebDriverAgent](https://github.com/appium/WebDriverAgent) app that you sign and install.

Both need Developer Mode. They also need Apple's developer disk image, which is gone after every restart, so
`ohand` tries to [download and mount it](docs/without-ddi.md) when it is missing. It comes from
[a public mirror on GitHub](https://github.com/doronz88/DeveloperDiskImage), and `ohand` checks its SHA-256.

```sh
ohand status                     # iPhone on the USB cable, native
ohand screen --image screen.png
ohand tap 0.5 0.25               # fractions of the screen, from the top left
ohand type "hello"

ohand pair ~/iphone.plist        # once, on the same Wi-Fi; or --cable
ohand --pairing-file ~/iphone.plist --host <iphone Tailscale IP> tap 0.5 0.25

ohand --runner http://<iphone>:8100 screen   # visible text, through a runner
```

`ohand pair` shows a 6-digit code. On the iPhone, open **Settings > Privacy & Security > Developer Mode >
Remote Device Pairing**, choose `orchardhand` and type the code. After that, the iPhone can be on any network with Tailscale.

### For AI agents

```sh
ohand serve --fake               # try it with a pretend iPhone
ohand approve <number>           # in another terminal: let in the agent whose page shows this number
```

Add the printed address to your agent as a Streamable HTTP MCP server. It opens a page with a number.
You approve that number in the terminal, after checking the app and what it may do. Agents cannot see or use protected
apps, and `ohand pause` stops all of them. See [login and access control](docs/access.md).

A real iPhone needs [HTTPS](docs/access.md#https). The server listens on Tailscale only and does not start without it.
See [the server guide](docs/serve.md) (Korean).

The runner has no authentication. Read [access and authentication](docs/security.md) (Korean) before you expose it to a network.

## Build

```sh
cargo build --release
```

To install for your user only, without administrator rights, and optionally start `ohand serve` at login:

```sh
scripts/install.sh               # macOS and Linux; --autostart, --uninstall
scripts\install.ps1              # Windows; -Autostart, -Uninstall
```

Windows also needs Apple's Apple Devices app, and Linux needs `usbmuxd`.

## Documentation

- [Login and access control](docs/access.md)

These documents are in Korean.

- [Feasibility](docs/feasibility.md): what was tested, what was only read about, and what is unknown
- [MCP server and installation](docs/serve.md)
- [Device observations](docs/observations.md) and [clean-room rules and sources](docs/clean-room.md)
- [Access and authentication](docs/security.md)
- [Developer disk image](docs/without-ddi.md): what works without it, and how it is restored
- [DroidPod feature comparison](docs/droidpod-parity.md)

## Name

orchard + farmhand: a hand that works the orchard for you.

## License

[MIT](LICENSE). It uses [idevice](https://github.com/jkcoxson/idevice) (MIT). The runner is built from
WebDriverAgent (BSD 3-Clause), which is downloaded at build time. This repository contains only a small patch to it
(see [LICENSES](LICENSES)).
