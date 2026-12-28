# Requirements and installation

## What you need

- An iPhone running iOS 27 or later, except the iPhone 18 family.
- A macOS, Windows or Linux host. Keep it running for remote access.
- [Tailscale](https://tailscale.com) on the host and iPhone. Join the same trusted Wi-Fi for guided pairing.
  You can also [pair manually by cable](connect.md#3-pair-for-tailscale).
- Git, [Rust](https://rustup.rs) 1.89 or later, Perl and a C compiler.

| Host | Build tools | For a USB cable only |
| --- | --- | --- |
| macOS | Run `xcode-select --install` for the compiler. Perl is included | No additional software |
| Windows | Install the C++ build tools requested by Rust and [Perl](https://strawberryperl.com) | Apple Devices |
| Linux | Install `perl`, `make` and `gcc` | `usbmuxd` |

A free Apple ID is enough. Standard setup needs no code signing or orchardhand app on the phone.
Only the optional [runner](../guides/runner.md) needs a signed build.

## Install

Build from the repository on the host.

```sh
git clone https://github.com/oobg/orchardhand
cd orchardhand
```

On macOS or Linux, run the shell installer.

```sh
scripts/install.sh
```

On Windows, run the PowerShell installer. The execution policy applies to this process only.

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

The installer builds the locked release profile and installs `ohand` for your user. It needs no administrator rights.
If the install folder is outside your `PATH`, follow the printed instructions to add it.

The first interactive installation starts [guided setup](first-start.md#2-pair-your-iphone).
Press Control-C to stop and run `ohand setup` to resume. Updates keep your configuration and skip setup.

## Installer options

| macOS and Linux | Windows | Effect |
| --- | --- | --- |
| `--no-setup` | `-NoSetup` | Skip interactive prompts. Use this when an agent installs the program |
| `--from FILE` | `-From FILE` | Install a trusted local build |
| `--check` | `-Check` | Check the requested operation without making changes |
| `--autostart` | `-Autostart` | Start [the MCP server](../serve.md) at login for a saved iPhone |
| `--remove-autostart` | `-RemoveAutostart` | Stop launching the server at login |
| `--uninstall` | `-Uninstall` | Remove the program and keep pairings and saved settings |

See [server installation options](../serve.md#install) for custom paths and login arguments.
To update a source installation, run the installer again from an updated checkout.

## Build without installing

From the repository root, run `cargo build --release --locked`. The executable is
`target/release/ohand` on macOS and Linux or `target\release\ohand.exe` on Windows.
Run it with `--help` to see the available commands.
