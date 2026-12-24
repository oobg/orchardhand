# Events

There are three ways to hear what happens, besides the Rust module:

| Way | For |
| --- | --- |
| `ohand events` | Watching everything in a terminal |
| `ohand wait <event>`, or `iphone_wait_event` over MCP | Waiting for one thing instead of asking again and again |
| `ohand hook add <event> -- <program>` | Running a program every time |

## Wait and hooks

| Event | Meaning | Noticed today |
| --- | --- | --- |
| `control.taken` | The owner took control | Yes |
| `control.returned` | The owner gave control back | Yes |
| `app.changed` | Another app came to the front | [Not yet](https://github.com/oobg/orchardhand/issues/75) |
| `control.lost` | The connection to the iPhone was lost | [Not yet](https://github.com/oobg/orchardhand/issues/75) |

```sh
ohand wait control.returned --timeout 300
ohand hook add control.taken -- say "You have the iPhone"
ohand hook list
ohand hook remove 1
```

**Silence does not mean that nothing changed.** `wait` says which it was:

| Outcome | Meaning | Exit code |
| --- | --- | --- |
| `came` | It happened while you waited | 0 |
| `already` | It was so before you asked. Only for the first two events | 0 |
| `timed_out` | Nothing was noticed in this time | 6 |
| `unknown` | Nobody can tell. It comes at once when `ohand` does not notice this event yet, and at the end when the owner took control again in between, maybe after returning it for a moment | 4 |

What happens between two calls can be missed. Look at the screen before you rely on it.
One agent can wait 4 times at once, and all agents together 24 times. Further calls get an error at once.

A hook gets the event as one line of JSON on its standard input:

```json
{"v":1,"seq":1,"at":"2026-01-02T03:04:05.678Z","type":"control.taken"}
```

- It never holds typed text or the name of an app.
- Only the owner adds hooks, on this computer. MCP has no tool for it. A program that runs as your user can add one too.
- **A hook can run late**, for example 20 seconds after the event when others are slow. Look at `at`, or check how things
  are now.
- A return that lasts less than 0.2 seconds can run no hook.
- No shell reads the command. The program starts in your home folder, and what it prints is thrown away.
- It gets no other environment variables of `ohand`, because they may hold keys and passwords. It only gets `PATH`, `HOME`,
  `TMPDIR`, `LANG` and `LC_*`. On Linux it also gets `DISPLAY`, `WAYLAND_DISPLAY`, `DBUS_SESSION_BUS_ADDRESS` and
  `XDG_RUNTIME_DIR`, which `notify-send` needs. On Windows it gets `Path` and the usual system and user folders.
- At most 4 hooks run at the same time, and each is ended after 10 seconds. There can be 20.
- When a hook ends, everything that it started is ended too. The same happens when `ohand serve` stops or its terminal is
  closed. On macOS and Linux, a program that leaves the process group of the hook goes on. When `ohand` is killed with
  `SIGKILL` there, running hooks go on too.
- Hooks run apart from everything that stops an input, so a slow one does not delay `ohand take`. When too many events
  come at once, some are left out with a warning.
- **Hooks only run while `ohand serve` or the connection of the commands is open.** With neither, `ohand take` runs no hook.
  `ohand wait` for the first two events needs neither.

While `ohand serve` runs, `ohand events` only shows who has control, with the same four fields that a hook gets.

## Taps and batches

`Control::events` in the [Rust module](../guides/open-connection.md) reports taps, batches and lost control as they
happen. Subscribe before you send an input, because earlier events are not repeated.
`ohand events --json` prints the same objects.

As JSON, one event looks like this. The values are made up.

```json
{
  "v": 1,
  "seq": 3,
  "at": "2026-01-02T03:04:05.678Z",
  "type": "input.tap",
  "input": 1,
  "state": "seen",
  "app": "com.apple.calculator",
  "point": { "x": 0.15, "y": 0.7, "unit": "fraction" },
  "since_ms": 140,
  "evidence": "stream",
  "reason": null
}
```

| Field | Meaning |
| --- | --- |
| `v` | Version. It changes when a field changes its meaning |
| `seq` | Grows by one. A gap means that you missed events, because only 256 wait for a slow reader |
| `at` | Time in UTC |
| `type` | `input.tap`, `input.batch`, or one of the [others](#other-events). Skip types you do not know, because more will follow |
| `input` | The same number for all events of one input. `Report::input` names it too |
| `state` | See below |
| `app` | Bundle ID of the app the input is for, or `home` |
| `point` | Where the tap goes, once that is known |
| `since_ms` | Milliseconds since the finger was lifted |
| `evidence` | `stream` when the screen stream showed the change |
| `reason` | Why it ended this way, in words |

## States

| State | Meaning |
| --- | --- |
| `queued` | Accepted. Nothing has gone out |
| `sent` | Touch and lift went out. The app may still have ignored them |
| `seen` | A still screen changed after the tap. Something else may have changed it |
| `no_change` | The screen was watched and stayed still. The tap may still have worked |
| `not_sent` | Nothing went out. Trying again is safe |
| `unknown` | It may have arrived. Look at the screen, and do not repeat it |

- A tap stays at `sent` when nobody could judge the screen, for example because it was moving.
- Taps in a batch get no further than `sent`. One `input.batch` tells how the whole batch ended.
- Swipes, scrolling, typing and single keys have no events yet.

## Other events

These have no `state`.

| Type | Meaning |
| --- | --- |
| `app.changed` | Something else came to the front while an input went out, and the rest of that input is held back. `input` is the number of the tap or batch, and empty for typing, keys and swipes. The event never names the new app; `Report::reason` does |
| `control.taken` | The owner uses the iPhone now. `reason` says why |
| `control.returned` | The owner gave it back |
| `control.lost` | The connection was lost or the iPhone stopped answering. `reason` says which |

`app.changed` only comes while an input runs, and only when the iPhone tells about its apps by itself. An app that your own
last tap opens does not cause it.

## An earlier test

An earlier version of `seen` ran on a real iPhone and was sometimes wrong. With the current rule, single
taps in Calculator and Settings showed `seen` 86 to 231 ms after the lift, and none showed it wrongly right at the lift.
In another app with a list, one tap stayed at `sent` and one was `seen` after 308 ms. Other iPhones were not tried.
