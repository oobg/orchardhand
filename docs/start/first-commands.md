# First commands

Work in a loop: look, act once, look again. An iPhone never confirms an input, and some taps are lost even though the
command succeeds.

```sh
ohand open com.apple.calculator      # bundle ID of the app
ohand screen --image before.png
ohand tap 0.15 0.7                   # 15% from the left, 70% from the top
ohand screen --image after.png
```

Look at `before.png` to find the point. `0 0` is the top left corner and `1 1` the bottom right.

`ohand` does not check which app is in front. If another app or Control Center has come up since your picture, the tap
goes there. The [Rust module](../guides/open-connection.md) checks the app before each input.

## Type text

Tap a text field first, then:

```sh
ohand type "hello"
```

This replaces the iPhone's clipboard and pastes. iOS asks "Allow Paste" every time, and someone has to allow it on the
iPhone. The command succeeds even if nobody does, so look at the screen.

## Lock the screen

```sh
ohand lock
```

Only you can unlock it again.

## What to expect

Over Tailscale through a relay server, a capture took about 4 to 9 seconds and a tap about 3 to 4 seconds. Every command
makes a new connection.

All commands and options are in the [reference](../reference/commands.md). Before you hand this to an agent, read
[Safety](../safety.md).
