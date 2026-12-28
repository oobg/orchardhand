# First commands

After [guided setup](first-start.md) or [manual pairing](connect.md), run these commands on the host.
Keep the iPhone unlocked and connected to Tailscale. The first connection needs Wi-Fi.

## Open an app and read the screen

```sh
ohand status
ohand open com.apple.calculator
ohand screen
```

`ohand screen` lists visible elements. To save a screenshot instead, run `ohand screen --image before.png`.

## Tap once and check the result

If Calculator shows zero and no calculation is in progress, tap the button labeled 7.

```sh
ohand tap --name 7
ohand screen --image after.png
```

Check the result before tapping again. When a name is ambiguous, use the
[choices shown by the command](../cli.md#tap-by-name).

For a tap by position, first save a fresh screenshot and choose a point on it.
For example, `ohand tap 0.15 0.7` taps 15% from the left and 70% from the top.

## Type text

Select a text field and match the keyboard shown on your iPhone.

```sh
ohand type "hello" --keyboard english
```

Use `--keyboard korean` for a Korean keyboard. Check the field after typing.

## Finish or troubleshoot

- `ohand lock` locks the screen. Unlock it on the iPhone.
- `ohand stop` closes the background command connection.
- [`ohand status`](../reference/status.md) explains connection problems. `ohand help results` explains command results.

Continue with the [command line guide](../cli.md) or [command reference](../reference/commands.md).
Read [Safety](../safety.md) before inviting an agent.
