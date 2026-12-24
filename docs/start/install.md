# Requirements and installation

## What you need

- An iPhone with iOS 27 or later. We tried one iPhone Air with iOS 27.2.1.
- A computer with macOS, Windows or Linux. Only macOS was tried with an iPhone.
- A cable for the first connection.
- [Rust](https://rustup.rs) 1.88 or later, because there are no downloads yet.
- On Windows, Apple's Apple Devices app. On Linux, `usbmuxd`.
- To work without the cable, [Tailscale](https://tailscale.com) on both the computer and the iPhone.

You do not need Xcode, a paid Apple developer account or an app on the iPhone.
[Using a runner](../guides/runner.md) is the exception.

## Build

```sh
git clone https://github.com/oobg/orchardhand
cd orchardhand
cargo build --release
./target/release/ohand --help
```

On Windows the program is `target\release\ohand.exe`. Put it in a folder on your `PATH` to call it as `ohand`, as the
other pages do.

Next: [connect an iPhone](connect.md).
