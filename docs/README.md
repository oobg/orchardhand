# orchardhand documentation

New here? Read the pages under Start in order.

## Start

1. [Requirements and installation](start/install.md)
2. [Connect an iPhone](start/connect.md)
3. [First commands](start/first-commands.md)

With VoiceOver: [Set up without looking at the screen](start/without-looking.md)

## Guides

1. [Keep one connection open](guides/open-connection.md) with the Rust module
2. [Send several steps at once](guides/batches.md)
3. [Use a runner](guides/runner.md) to read the screen as text
4. [Connect through a local proxy](guides/proxy.md), when Tailscale runs without root
5. [Accessibility check](check.md) of one screen, not a command yet
6. [Login and access control](access.md): connect an AI agent to the MCP server, pause it and protect apps
7. [MCP server and install scripts](serve.md)
8. [Use a cloud agent](guides/cloud-agent.md) with its own Linux computer, and how it works fast

## Reference

1. [Commands](reference/commands.md)
2. [Results and reasons](reference/results.md)
3. [Screen elements](reference/screen-elements.md)
4. [Events](reference/events.md)

## Safety

1. [Safety](safety.md): who can control the iPhone, what is not blocked, and what the network can see

## Contributors

1. [How to contribute](contributors/README.md): build, tests, clean-room rules and how to change these pages

Records of what we saw and measured:

1. [Observations on a real iPhone](observations.md)
2. [Feasibility](feasibility.md) (Korean): what was tested, what was only read about, and what is unknown
3. [Control module: sources and measurements](spec/sources-control.md) (Korean)
4. [MCP server: sources](spec/sources-server.md) (Korean)
5. [Without the developer image](without-ddi.md): what still works, and how the image is restored
6. [Access and authentication](security.md) (Korean): how the runner was restricted and tested

Specifications. **They describe goals, not what `ohand` does today:**

1. [Device control](spec/device-control.md) and [its sources](spec/sources.md)
2. [Screen reading protocol](spec/screen-reading-protocol.md)
3. [Screen tree format](spec/screen-tree-format.md) and its [JSON Schema](spec/screen-tree.schema.json)

Research and rules:

1. [Compared with ADB](spec/adb-comparison.md)
2. [Compared with DroidPod](droidpod-parity.md)
3. [Tapping without the developer image](spec/tap-without-image.md)
4. [Clean-room rules and sources](clean-room.md)

## Not in main yet

| Planned | Issue |
| --- | --- |
| More commands, over one connection that stays open | [#12](https://github.com/oobg/orchardhand/issues/12) |
| Code mode in the MCP server | [#19](https://github.com/oobg/orchardhand/issues/19) |
| Take control back from an agent | [#26](https://github.com/oobg/orchardhand/issues/26) |
| Watch the iPhone in a browser | [#27](https://github.com/oobg/orchardhand/issues/27) |
| Aliases and presets | [#35](https://github.com/oobg/orchardhand/issues/35) |
| Commands to go home, go back and switch apps. The [Rust module](guides/open-connection.md#move-between-apps) can | [#29](https://github.com/oobg/orchardhand/issues/29) |
| Read the screen as text without a runner | [#15](https://github.com/oobg/orchardhand/issues/15) |
| Pair over Wi-Fi, without a cable | [#66](https://github.com/oobg/orchardhand/issues/66) |
| Reach the iPhone from a cloud agent through an HTTP proxy | [#67](https://github.com/oobg/orchardhand/issues/67) |
| Guided first setup | [#16](https://github.com/oobg/orchardhand/issues/16) |
