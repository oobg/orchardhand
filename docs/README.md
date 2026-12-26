# orchardhand documentation

New here? **[First start](start/first-start.md)** is the only page that you need.

## Start

1. [First start](start/first-start.md): from nothing to an agent that uses your iPhone
2. [Requirements and installation](start/install.md), with all options
3. [Connect an iPhone by hand](start/connect.md), without the setup
4. [First commands](start/first-commands.md), to control the iPhone yourself

With VoiceOver: [Set up without looking at the screen](start/without-looking.md)

## Guides

1. [Command line](cli.md): control the iPhone from a terminal, like adb. Also [routines that run by the
   clock](cli.md#routines-that-run-by-the-clock), [short names](cli.md#short-names),
   [presets](cli.md#presets) and [what the commands did](cli.md#history)
2. [Keep one connection open](guides/open-connection.md) with the Rust module
3. [Send several steps at once](guides/batches.md)
4. [Use a runner](guides/runner.md), an app on the iPhone that you sign yourself. Most people need none
5. [Connect through a local proxy](guides/proxy.md), when Tailscale runs without root
6. [Accessibility check](check.md) of one screen
7. [Network activity](network.md) of a Safari tab, for listening
8. [Login and access control](access.md): connect an AI agent to the MCP server, take control back, also [from the
   iPhone](access.md#from-the-iphone), and protect apps
9. [MCP server and install scripts](serve.md)
10. [Use a cloud agent](guides/cloud-agent.md) with its own Linux computer, and how it works fast
11. [Ask by voice](guides/ask-by-voice.md) with a shortcut on the iPhone, also [in Korean](guides/ask-by-voice.ko.md)
12. [Ask several times in one shortcut](guides/voice-rounds.md)

## Reference

1. [Commands](reference/commands.md)
2. [Results and reasons](reference/results.md)
3. [Screen elements](reference/screen-elements.md)
4. [Events](reference/events.md), and how to [wait for one or run a program](reference/events.md#wait-and-hooks)
5. [`ohand status`](reference/status.md): why the iPhone cannot be controlled, and what to do
6. [`ohand state`](reference/state.md): what `ohand` last knew about the screen
7. [Learned times](reference/learned-times.md): what `ohand stats` stores

## Safety

1. [Safety](safety.md): who can control the iPhone, what is not blocked, and what the network can see

## Contributors

1. [How to contribute](contributors/README.md): build, tests, clean-room rules and how to change these pages

Records of what we saw and measured:

1. [Observations on a real iPhone](observations.md)
2. [Feasibility](feasibility.md): what was tested, what was only read about, and what is unknown
   - [One screen frame on the iPhone](phone-local-link.md)
3. [Control module: sources and measurements](spec/sources-control.md), with a few lines in Korean
4. [MCP server: sources](spec/sources-server.md)
5. [Without the developer image](without-ddi.md): what still works, and how the image is restored
6. [Access and authentication](security.md): how the runner was restricted and tested

Specifications. **They describe goals, not what `ohand` does today:**

1. [Device control](spec/device-control.md) and [its sources](spec/sources.md)
2. [Screen reading protocol](spec/screen-reading-protocol.md)
3. [Screen tree format](spec/screen-tree-format.md) and its [JSON Schema](spec/screen-tree.schema.json)
4. [Web Inspector protocol](spec/web-inspector-protocol.md): reading Safari's network activity
5. [Set up and check control on one iPhone](spec/one-iphone.md)

Research and rules:

1. [Compared with ADB](spec/adb-comparison.md)
2. [Compared with DroidPod](droidpod-parity.md)
3. [Tapping without the developer image](spec/tap-without-image.md)
4. [Clean-room rules and sources](clean-room.md)

## Not in main yet

| Planned | Issue |
| --- | --- |
| Code mode in the MCP server | [#19](https://github.com/oobg/orchardhand/issues/19) |
| Set up with one command | [#111](https://github.com/oobg/orchardhand/issues/111) |
