<p align="center">
  <img src="assets/logo.png" alt="orchardhand logo" width="160">
</p>

<h1 align="center">orchardhand</h1>

<p align="center">Control your iPhone from a terminal or an AI agent over Tailscale.</p>

<p align="center"><a href="README.ko.md">한국어</a></p>

## Features

- Open apps, read the screen as text or save a screenshot.
- Tap by name or position, swipe and type in English or Korean.
- Invite agents through the MCP server, protect selected apps and take your iPhone back with `ohand take`.

## Quick start

Use a macOS, Windows or Linux host and an iPhone running iOS 27 or later. The iPhone 18 family is not yet supported.
Connect both to [Tailscale](https://tailscale.com) and join the same Wi-Fi for pairing.
A free Apple ID is enough. The standard setup needs no orchardhand app on the iPhone.

Install [the build prerequisites](docs/start/install.md#what-you-need), including Rust 1.89 or later, Perl and a C compiler.

```sh
git clone https://github.com/oobg/orchardhand
cd orchardhand
```

**macOS and Linux**

```sh
scripts/install.sh
```

**Windows (PowerShell)**

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

The installer starts [guided setup](docs/start/first-start.md). Follow the prompts to enable Developer Mode and pair
your iPhone. Run `ohand setup` to resume. Keep the host running while an agent uses your iPhone.

## Common commands

To use the CLI on its own, press Control-C at the invitation prompt. Try these commands with Calculator at zero.

```sh
ohand status                       # Check the connection
ohand open com.apple.calculator    # Open Calculator
ohand screen                       # Read the screen
ohand tap --name 7                 # Tap the button labeled 7
ohand screen --image result.png    # Save the result
```

## Documentation

[All guides](docs/README.md) · [First commands](docs/start/first-commands.md) ·
[Agent access](docs/access.md) · [Safety](docs/safety.md) · [VoiceOver](docs/start/without-looking.md) · [Voice shortcuts](docs/guides/ask-by-voice.md)

## License

[MIT](LICENSE) · [Third-party licenses](LICENSES)
