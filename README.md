<p align="center">
  <img src="assets/logo.png" alt="orchardhand logo" width="180">
</p>

<h1 align="center">orchardhand</h1>

<p align="center">Give your AI agent a real iPhone. Let it see, tap, and type.</p>

> **Status:** early experiment, tried on one iPhone (iOS 27.2.1) from a Mac. Without a cable, `ohand` can
> take screenshots, tap and open apps over Tailscale. The commands were rewritten since and have not been tried on an
> iPhone. **`tap`, `swipe` and `type` do not work there yet**, because every command makes a new connection, which iOS
> also refuses on cellular.
> After the iPhone restarts, `ohand` restores the developer image, which has worked once. The runner has not been tried
> on a real iPhone.
> There is no MCP server and no authentication. See [what is and is not verified](docs/feasibility.md) (Korean).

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
ohand pair ~/iphone.plist                                      # once, over the cable
ohand use <iPhone Tailscale IP> --pairing-file ~/iphone.plist  # once
ohand open com.apple.calculator
ohand screen --image screen.png
ohand tap 0.5 0.25               # fractions of the screen, from the top left

ohand --runner http://<iphone>:8100 screen   # visible text, through a runner
```

See [Command line](docs/cli.md) for all commands and exit codes. `ohand screen`, `tap`, `type` and `open` no longer work over the cable.

The runner has no authentication. Read [access and authentication](docs/security.md) (Korean) before you expose it to a network.

## Build

```sh
cargo build --release
```

Windows also needs Apple's Apple Devices app, and Linux needs `usbmuxd`.

## Documentation

- [Command line](docs/cli.md)

These documents are in Korean.

- [Feasibility](docs/feasibility.md): what was tested, what was only read about, and what is unknown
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
