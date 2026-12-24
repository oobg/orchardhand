# Requirements and installation

## What you need

- An iPhone with iOS 27 or later. We tried an iPhone Air and an iPhone 13 Pro Max, both with iOS 27.2.1.
- A computer with macOS, Windows or Linux. Only macOS was tried with an iPhone.
- [Tailscale](https://tailscale.com) on both the computer and the iPhone.
- The same Wi-Fi for both, once, to pair them. A cable works too.
- [Rust](https://rustup.rs) 1.89 or later, because there are no downloads yet.
<<<<<<< HEAD
- To build it, Perl and a C compiler, because OpenSSL is built too. macOS has Perl, and its compiler comes with
  `xcode-select --install`. On Windows, install [Strawberry Perl](https://strawberryperl.com) and the C++ build tools that
  Rust asks for. On Linux, install `perl`, `make` and `gcc`.
- On Windows, Apple's Apple Devices app. On Linux, `usbmuxd`.
- To work without the cable, [Tailscale](https://tailscale.com) on both the computer and the iPhone.
=======
- Only for the cable: Apple's Apple Devices app on Windows, or `usbmuxd` on Linux.
>>>>>>> origin/main

You do not need Xcode, a paid Apple developer account or an app on the iPhone.
[Using a runner](../guides/runner.md) is the exception.

## Build

```sh
git clone https://github.com/oobg/orchardhand
cd orchardhand
cargo build --release
./target/release/ohand --help
```

On Windows the program is `target\release\ohand.exe`.

## Install

```sh
scripts/install.sh               # macOS and Linux
scripts\install.ps1              # Windows
```

This builds `ohand` and puts it in `~/.local/bin`, or `%LOCALAPPDATA%\Programs\orchardhand` on Windows. It needs no
administrator rights and does not change your `PATH`. Add that folder to your `PATH` to call it as `ohand`, as the other
pages do.

`--uninstall` (`-Uninstall`) removes it. Your pairing file stays. `--autostart` (`-Autostart`) also starts the MCP server
when you log in. Read [Login and access control](../access.md) before you use that.

Next: [connect an iPhone](connect.md), or [set up without looking at the screen](without-looking.md) with VoiceOver.
