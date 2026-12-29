# Verification notes

Use the [setup guide](../start/first-start.md) to connect a phone. This page records the scope of past checks.
A successful command alone does not confirm that the screen changed.

## Coverage

| Area | Evidence | Limits |
| --- | --- | --- |
| Host and pairing | [Wi-Fi pairing](../spec/sources-control.md#pairing-without-a-cable) and Tailscale connections from macOS to iOS 27.2.1 | Windows and Linux builds and automated tests do not establish device support |
| Screen and input | [Device observations](../observations.md) and [control module measurements](../spec/sources-control.md) cover screenshots, app launches, taps, swipes, locking and English and Korean typing | Some taps were missed. Check the resulting screen before sending more input |
| Screen text | [Calculator and Settings](../spec/screen-reading-protocol.md#91-reading-the-whole-screen-d3) returned text and positions on an iPhone | The protocol checks cover selected screens and orientations |
| Restart | [Image restore](../without-ddi.md) succeeded once after a restart | Unlock the iPhone first. A new connection needs Wi-Fi |
| Setup and MCP | An earlier macOS setup reached a tap in Calculator. One agent used Calculator on a real iPhone | The current invitation prompts, automatic checks and screen reader flow still need device verification |
| Browser view | Earlier video playback ran on a Mac with an iPhone 13 Pro Max | The current start and stop controls were checked with simulated replies |
| Cloud host | A Linux VM built the CLI and reached the iPhone through a proxy | The proxy closed the second connection before control was established |
| Saved logins | Simulated vault and device responses | No hardware login was established in these checks |
| Shortcuts and routines | Simulated requests cover taking the iPhone back, voice requests, hooks and scheduled routines | The complete Shortcuts and VoiceOver flows still need hardware checks |
| Safari | [Service check-in](../observations.md#web-inspector-service) succeeded | A check-in alone does not verify network capture |
| Optional runner | Simulator, unsigned builds and simulated replies | Signing with a free Apple ID, installing, renewing and running a session on a physical iPhone remain unverified |

For individual commands, see the [command matrix](../reference/commands.md).
Keep observations tied to the hardware, OS, date and build used. Record subsequent changes separately.

Run `cargo test --locked --lib serve::tests::voice` for simulated dictation, preset safeguards and the
iPhone-only setup page. Run `node --test tests/voice-setup.mjs` for clipboard and feedback tests.
On a real iPhone, check [setup with VoiceOver](../guides/ask-by-voice.md#on-the-computer) in both languages,
including a denied copy and an expired page. Verify that the address is never spoken.

The [reader tests](../../tests/control/reader.rs) use a simulated, monitored iPhone. Run them with
`cargo test --locked --test control reader::`. The simulated AX scan takes 150 ms. The cache test
checks both elapsed virtual time (under 1 ms) and the number of device requests. This is a regression
check for extra phone calls. A layout change forces a new scan. With a stable app and AX root,
a quick full screen takes no process list, while an inspection checks the list after the scan.
The tests also simulate a missed app switch, a process list arriving after the screen settles
and an eight-tap batch during a ten-second idle scan. When the first idle check finds a protected
app, the AX request count stays at two from 122 through 245 seconds despite stale heartbeats.
All times are virtual.

## Check the server without a phone

With Tailscale running, start a simulated iPhone in one terminal and invite an agent in another.

```sh
ohand serve --fake
```

```sh
ohand invite
```

Follow the [invitation instructions](../access.md#invite-an-agent). End the server with Control-C.

The [connection check test](../../src/serve/tests/fixed_check.rs) runs locally with a simulated device.
It checks a yes-or-no connection result, invalid arguments, timeouts and loss of access.
The test helper is separate from the public commands.

```sh
cargo test --locked --lib serve::tests::fixed_check
```

## Verify a host and one iPhone

1. On a trusted host, follow [guided setup](../start/first-start.md) with both devices on Tailscale and the same Wi-Fi.
   Confirm the phone and enter codes on the iPhone. Use the owner's own device and a non-sensitive screen.
2. Before inviting an agent, follow the [optional checks](../reference/status.md#before-inviting-an-agent).
   Record connection, screen reading and input separately. Skip the tap with VoiceOver.
3. For the setup invitation, start with Calculator at zero and no pending calculation. Compare the display before
   and after one tap on 7. A pre-existing 7 or an unreadable result leaves the tap unconfirmed. Never retry automatically.
4. Check `ohand take` and `ohand give` from the host. Check the [shortcut](../access.md#from-the-iphone)
   separately. Record whether the owner could stop input and whether any action was still pending.
5. Record a Wi-Fi to cellular transition separately from opening a new connection. After a restart, unlock the phone,
   reconnect on Wi-Fi and check the resulting screen before continuing.

## Rust control module

| On one real iPhone | With a simulated device only |
| --- | --- |
| App in front, lock state, captures, opening an app | Volume buttons, single keys other than Return |
| Single taps, batches of taps on points, swipes between two points, the Return key | Double taps, long presses |
| Home button, app switcher | Pressing Home again when the first press only closed the app switcher |
| Scrolling, once each way | Finding elements by name |
| Typing Korean and English | Stopping and closing while an input runs |

Going back worked on a real iPhone in the test build of [#23](https://github.com/oobg/orchardhand/pull/23).

Some checks were added after the tests on the real iPhone. The [record](../spec/sources-control.md) has the
numbers and what is still assumed.

## Optional app checks

On macOS, [the Runner Setup checks](../../runner/Tests/run.sh) use an in-memory counter and simulated replies.
An unsigned build checks compilation. [Runner Setup](../guides/runner-setup.md) can press a button in its own app.
Controlling other apps still requires the external host.

See [phone-local experiments](../phone-local-link.md) for the limits of the display and pairing prototypes.

## Screen rotation

Both landscape directions have simulated coverage only. On an authorized test iPhone, stop other connections and follow
[`examples/turn.rs`](../../examples/turn.rs) with Calculator. Keep the pairing file and pictures private. Record the
orientation values, notification timing, video and tree dimensions, and which keys were hit in both directions.
Compare the owner view, a grid cell and a zone with the phone. Turn it between a reading and a tap and check that
the step stops. Repeat in a landscape-only app and with rotation lock. Record a missed change as well as a successful one.
