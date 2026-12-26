# First commands

Work in a loop: look, act once, look again. An iPhone never confirms an input, and some taps are lost even though the
command succeeds.

```sh
ohand use <iPhone Tailscale IP> --pairing-file ~/iphone.plist   # once
ohand open com.apple.calculator      # bundle ID of the app
ohand screen --image before.png
ohand tap 0.15 0.7                   # 15% from the left, 70% from the top
ohand screen --image after.png
```

These commands reach the iPhone over Tailscale, not over the cable.

Look at `before.png` to find the point. `0 0` is the top left corner and `1 1` the bottom right.

If another app has come to the front since your picture, or the place you tap looks different, nothing is sent.
`ohand` cannot tell when Control Center covers the app.

## Type text

Tap a text field first, then:

```sh
ohand type "hello" --keyboard english
```

Name the keyboard that is on the iPhone's screen now, `english` or `korean`. `ohand` presses its keys and does not use the
clipboard.

## Lock the screen

```sh
ohand lock
```

Only you can unlock it again.

## When something does not work

`ohand status` checks the connection. [Check screen reading or one tap](../reference/status.md#before-inviting-an-agent) separately.
`ohand help results` explains every reason that a command can give.

## What to expect

Through a Tailscale relay server, a tap took 1 to 4 seconds and opening an app 3 to 8 seconds. Apps with many photos
are much slower. The first command opens a connection that the next ones use, and `ohand stop` closes it.

[Command line](../cli.md) explains every command, and the [reference](../reference/commands.md) lists the options. Before you hand this to an agent, read
[Safety](../safety.md).
