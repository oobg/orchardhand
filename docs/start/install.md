# Requirements and installation

## What you need

- An iPhone with iOS 27 or later. We tried an iPhone Air and an iPhone 13 Pro Max, both with iOS 27.2.1.
  The iPhone 18 family is not supported yet.
- A computer with macOS, Windows or Linux. Only macOS was tried with an iPhone.
- [Tailscale](https://tailscale.com) on both the computer and the iPhone.
- The same Wi-Fi for both, once, to pair them. A cable works too.
- [Rust](https://rustup.rs) 1.89 or later, because there are no downloads yet.
- To build it, Perl and a C compiler, because OpenSSL is built too. macOS has Perl, and its compiler comes with
  `xcode-select --install`. On Windows, install [Strawberry Perl](https://strawberryperl.com) and the C++ build tools that
  Rust asks for. On Linux, install `perl`, `make` and `gcc`.
- Only for the cable: Apple's Apple Devices app on Windows, or `usbmuxd` on Linux.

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
```

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1   # Windows
```

Without the first part, Windows usually refuses to run scripts. It counts for this command only and changes no setting.

This builds `ohand` and puts it in `.local/bin`, `bin` or `.cargo/bin` in your home folder, the first of them that is in
your `PATH` already. Then you can call it as `ohand`, as the other pages do. If none is, it goes to `~/.local/bin`, or
`%LOCALAPPDATA%\Programs\orchardhand` on Windows. It needs no administrator rights and does not change your `PATH`. At the
end it shows one line to copy that adds the folder.

In a terminal on a Korean computer, the script says the beginning, the end and the usual errors in Korean. While it
builds, it says every 30 seconds that it still works.

After the first installation in a terminal, [`ohand setup`](first-start.md#2-do-what-the-setup-says) begins by itself and
connects your iPhone. Press Control-C to do that later. `--no-setup` (`-NoSetup`) leaves it out. An update never begins it.

An agent that installs `ohand` always needs `--no-setup` (`-NoSetup`). Setup waits for a person at the iPhone, so the
command of the agent might never end.

`--uninstall` (`-Uninstall`) removes it. Your pairing file stays. `--autostart` (`-Autostart`) also starts the MCP server
when you log in. Read [Login and access control](../access.md) before you use that.

## Install without building

**There is no release yet, so this does not work for now.** These commands get the newest release, compare its checksum
and install it in the same place:

```sh
# macOS and Linux
curl -fsSL https://raw.githubusercontent.com/oobg/orchardhand/main/scripts/install.sh | bash
```

```powershell
# Windows
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/oobg/orchardhand/main/scripts/install.ps1)))
```

There are files for macOS and Linux on arm64 and x86_64, and for Windows on x86_64. Linux needs glibc 2.35 or later, as
in Ubuntu 22.04 and Debian 12. On another system, build it.

The files are not signed by Apple or Microsoft. The commands above are not affected by that, but a file from a browser is:

- **macOS** says that it cannot check the program. Allow it in System Settings > Privacy & Security > Open Anyway.
- **Windows** says that it protected your PC. Choose More info > Run anyway. Smart App Control can block it completely.

`ohand` [says when there is a new version](../cli.md#new-versions). To install it, answer `ohand update` in a
terminal, or run the same command again.

To see that a file was built from this repository, use the GitHub CLI: `gh attestation verify FILE --repo oobg/orchardhand`.

Next: [`ohand setup`](first-start.md#2-do-what-the-setup-says), or [connect an iPhone by hand](connect.md).
