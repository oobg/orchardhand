# Events

`Control::events` in the [Rust module](../guides/open-connection.md) reports taps, batches and lost control as they happen.
Subscribe before you send an input, because earlier events are not repeated. The commands of `ohand` do not print events yet.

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
