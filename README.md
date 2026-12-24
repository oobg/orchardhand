<p align="center">
  <img src="assets/logo.png" alt="orchardhand logo" width="180">
</p>

<h1 align="center">orchardhand</h1>

<p align="center">Give your AI agent a real iPhone. Let it see, tap, and type.</p>

> **Status:** early experiment. The `ohand` command builds, but it has **not controlled a real iPhone yet**.
> There is no MCP server and no authentication. See [what is and is not verified](docs/feasibility.md) (Korean).

## Goals

- iOS 27 or later.
- Control it from Windows, Linux or macOS. You should not need a Mac or Xcode to use it.
- Works without a paid Apple developer account.

## How it works

`ohand` has two ways to reach an iPhone, behind the same commands:

- **Native** uses the developer services built into iOS 27. Nothing is installed on the phone.
- **Runner** talks to a [WebDriverAgent](https://github.com/appium/WebDriverAgent) app that you sign and install.

Both need Developer Mode and a mounted developer disk image.

```sh
ohand status                     # iPhone on the USB cable, native
ohand screen --image screen.png
ohand tap 0.5 0.25               # fractions of the screen, from the top left
ohand type "hello"

ohand --runner http://<iphone>:8100 screen   # visible text, through a runner
```

The runner has no authentication. Read [access and authentication](docs/security.md) (Korean) before you expose it to a network.

## Build

```sh
cargo build --release
```

Windows also needs Apple's Apple Devices app, and Linux needs `usbmuxd`.

## Documentation

These documents are in Korean.

- [Feasibility](docs/feasibility.md): what was tested, what was only read about, and what is unknown
- [Access and authentication](docs/security.md)
- [DroidPod feature comparison](docs/droidpod-parity.md)

## Name

orchard + farmhand: a hand that works the orchard for you.

## License

[MIT](LICENSE). It uses [idevice](https://github.com/jkcoxson/idevice) (MIT). The runner is built from
WebDriverAgent (BSD 3-Clause), which is downloaded at build time and is not part of this repository.
