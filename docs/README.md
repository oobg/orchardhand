# orchardhand documentation

Start with [guided setup](start/first-start.md) or [the VoiceOver guide](start/without-looking.md).
Run `ohand` on a computer connected to your iPhone over Tailscale. A free Apple ID is enough.

## Get started

1. [Install on macOS, Windows or Linux](start/install.md)
2. [Pair your iPhone](start/first-start.md) or [connect manually](start/connect.md)
3. [Try the first commands](start/first-commands.md)
4. [Review safety settings](safety.md) and [invite an agent](access.md#invite-an-agent)

If you get stuck, run [`ohand status`](reference/status.md) or [resume setup](reference/setup.md).

## Guides

| I want to… | Read |
| --- | --- |
| Use the terminal | [Command line](cli.md) · [Tap by name](cli.md#tap-by-name) · [Type text](start/first-commands.md#type-text) |
| Repeat a task | [Presets](cli.md#presets) · [Routines](cli.md#routines-that-run-by-the-clock) · [History](cli.md#history) |
| Manage agents | [MCP server](serve.md) · [Permissions](access.md) · [Protected apps](access.md#protected-apps) · [Take back the iPhone](access.md#take-control) |
| Connect a remote host | [Cloud agent](guides/cloud-agent.md) · [Local proxy](guides/proxy.md) |
| Use Shortcuts | [Ask by voice](guides/ask-by-voice.md) · [말로 부탁하기](guides/ask-by-voice.ko.md) · [Follow-up questions](guides/voice-rounds.md) |
| Inspect a screen or web page | [Accessibility checks](check.md) · [Safari network activity](network.md) |
| Use the Rust module | [Keep a connection open](guides/open-connection.md) · [Send a batch](guides/batches.md) |
| Use an optional signed app | [Runner](guides/runner.md) · [Runner Setup](guides/runner-setup.md) |

## Reference

- [Commands](reference/commands.md) · [Setup](reference/setup.md) · [Connection status](reference/status.md)
- [Results and reasons](reference/results.md) · [Screen elements](reference/screen-elements.md) · [Last known state](reference/state.md)
- [Events and hooks](reference/events.md) · [Timing data](reference/learned-times.md)

## Contributing

The [contributor guide](contributors/README.md) covers development, verification, design notes and clean-room rules.
