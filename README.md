<p align="center">
  <img src="assets/logo.png" alt="orchardhand logo" width="160">
</p>

<h1 align="center">orchardhand</h1>

<p align="center">Control your iPhone from a terminal or an AI agent over Tailscale.</p>

English / [한국어](README.ko.md)

## Features

- Open apps, read the screen as text or save a screenshot.
- Tap by name or position, swipe and type in English or Korean.
- Invite agents through the MCP server, protect selected apps and take your iPhone back with `ohand take`.

## How it works

With Apple's Developer Mode and developer disk image, orchardhand needs no companion app or jailbreak on your iPhone.
The host uses remote accessibility and input services only over your Tailscale network (tailnet).

## Quick start

Use a macOS, Windows or Linux host and an iPhone running iOS 27 or later.
The iPhone 18 family is not yet supported because it requires a [different developer disk image format](docs/without-ddi.md#where-the-image-comes-from).
Connect both to [Tailscale](https://tailscale.com) and join the same Wi-Fi for pairing.
A free Apple ID is enough.

If a stable release is available, [install without building](docs/start/install.md#install-without-building).
To build from source, install [the build prerequisites](docs/start/install.md#what-you-need),
including Rust 1.89 or later, Perl and a C compiler.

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

## For AI agents

CLI access gives an agent the same permissions as the owner. Give untrusted agents only an MCP connection.

- Ask the user to run [`ohand invite`](docs/access.md#invite-an-agent) on the host. Use the one-time invitation
  to connect to the [MCP server](docs/serve.md).
- Read the screen with `iphone_read_screen` over MCP or `ohand screen --json` in the [CLI](docs/reference/commands.md).
- In the CLI, batch related actions whenever possible. Use `ohand taps` for buttons that stay in place and `ohand run` for navigation or mixed steps.
  Read the screen again only when the state changes or you need to verify a result.
- Leave [protected apps](docs/access.md#protected-apps) to the user. If the user takes the iPhone back with
  `ohand take`, stop immediately and wait for them to run `ohand give`.

## Documentation

- [All guides](docs/README.md)
- [First commands](docs/start/first-commands.md)
- [Agent access](docs/access.md)
- [Safety](docs/safety.md)
- [VoiceOver](docs/start/without-looking.md)
- [Voice shortcuts](docs/guides/ask-by-voice.md)

## License

[MIT](LICENSE) · [Third-party licenses](LICENSES)
