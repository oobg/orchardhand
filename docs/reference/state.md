# `ohand state`

It says what `ohand` last knew about the screen. It asks the iPhone nothing, so it answers at once, also while another
command runs.

```
$ ohand state
In front: com.apple.calculator
Covered: no
Keyboard: none
Orientation: portrait
4 s old. It may have changed since.
```

**This is only a hint.** Look at the screen before you rely on it. No input relies on it: `ohand` checks the app in front
again right before each one.

What it knows comes from other commands and from agents, when they read the screen or check the app in front. Without a
connection, or before the first of them, nothing is known. `ohand state` does not connect.

## Watch

`ohand state --watch` goes on until Ctrl-C and prints a line whenever something else is known. `--json` prints one object
per line. It does not ask the iPhone either, so **it only tells what other commands and agents find out**. An app that you
open by hand shows up with their next look. `at`, `age_ms` and `sure` alone make no new line.

It starts no connection. Without one, it says that nothing is known and goes on when there is one.

To run a program or to wait for a change, use the event [`screen.state`](events.md#wait-and-hooks). It says only that
something else is known, not what. [`app.changed`](events.md#what-the-iphone-tells) says which app came, and
[`orientation.changed`](events.md#orientation) which way the screen turned.

## JSON

```json
{"v":1,"at":"2026-01-02T03:04:05.678Z","age_ms":4200,"place":"app","app":"com.apple.calculator","covered_by":null,"keyboard":null,"orientation":"portrait","sure":false,"reason":null}
```

What nobody knows is `unknown`. `null` means that there is none.

| Field | Values | Meaning |
| --- | --- | --- |
| `v` | 1 | Version. It changes when a field changes its meaning |
| `at` | time in UTC, `unknown` | When the oldest part of this answer was asked for. `unknown` when `app` is `hidden` |
| `age_ms` | milliseconds, `unknown` | How long ago that was. `unknown` when `app` is `hidden` |
| `place` | `app`, `home`, `app_switcher`, `locked`, `unknown` | What is in front |
| `app` | bundle ID, `hidden`, `unknown`, null | `hidden` when you protect it, or when a protected app could be on the screen |
| `covered_by` | `control_center`, `notification_center`, `alert`, `siri`, `system`, `unknown`, null | What iOS shows over the app. `alert` includes permission questions |
| `keyboard` | `korean`, `english`, `other`, `unknown`, null | The keyboard on the screen. `other` is for example one for numbers |
| `orientation` | `portrait`, `landscape_left`, `landscape_right`, `upside_down`, `unknown` | Which way the screen was turned. `unknown` when `app` is `hidden` |
| `sure` | boolean | `true` when the screen was watched ever since, did not change, and nothing was sent. `false` when `app` is `hidden` |
| `reason` | object or null | Why nothing is said, for example `taken_over` while you have control. The exit code is 1 then |

- `system` means something covers the app but the reading cannot identify it. A blank app name alone is common to
  several iOS screens. A specific name needs an explicit heading, a container identifier or a pair of permission
  buttons. A customized Control Center, a different language or conflicting signs can leave the answer at `system`.
  `ohand screen --ids` can supply identifiers that a quick reading leaves out.
- `covered_by` and `keyboard` normally need a reading of the screen, such as `ohand screen` without `--image`.
  After an input they are `unknown` until the next check. On the Home Screen, a blank name alone leaves
  `covered_by` at `unknown`. With no protected apps, a foreground process for a permission question can also
  identify an `alert` while `place` remains `unknown`.
- On a watched screen, a system overlay can change the accessibility root while the iPhone keeps naming the
  same app. `ohand screen` still refuses the changed reading with `app_changed`. If a fresh check confirms
  the same allowed app, `state` can report the cover without showing text from that reading.
- `orientation` can also come from taking a picture, checking an input or seeing movement settle in an open video.
  The last answer can be old. Input checks the direction again.
- When a reading finds app cards, `place` is `app_switcher` and `app` is null, even if you opened it by hand.
  With any protected app, `ohand screen` refuses the list with `app_switcher`. Only that refusal can tell state
  about the list. No card text, keyboard or orientation comes from the refused reading. The block survives
  a restart and incomplete readings. Open an app and wait for the screen to change and settle.
- A keyboard from another company may not be noticed.
- Only what `ohand` saw since you last gave control back or changed the protected apps is said. Before the next look,
  nothing is known.
- `sure` is mostly `false`, because the screen is only watched while `ohand` is ready for input. A small change can be
  missed.
- **While an `ohand login` runs, it stands still.** It says what was known before, with the same `at` and `age_ms`.
  This does not reach an `ohand` with another folder that has its own connection to the same iPhone.
- It does not keep the connection open. That closes 30 minutes after the last other command, however often you ask.

## For agents

`iphone_status` gives the same object as `screen`, only to agents that may see the screen. To find out whether the iPhone
can be controlled, it asks for the app in front anyway. So `app` is new then, and the rest can be older.

It does not count as a look. A tap, a scroll or a text still needs a new picture or a new reading.

## On your page

`ohand view` shows it in one line, such as `Calculator, Korean keyboard, 4 s ago`. The page asks the iPhone nothing for that,
so the line can be old. It is empty while you have control. A screen reader only reads it when the app changes or something
covers it and that stays so for 3 seconds, not every second.

**Device coverage.** On iOS 27.2.1, notification and location permission prompts had blank app names.
The card trait was seen on an iPhone 13. The specific cover names and the refusal after opening the switcher by
hand have only been tested with a pretend iPhone.
