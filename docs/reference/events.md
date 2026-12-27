# Events

There are four ways to hear what happens, besides the Rust module:

| Way | For |
| --- | --- |
| `ohand events` | Watching everything in a terminal |
| `ohand wait <event>`, or `iphone_wait_event` over MCP | Waiting for one thing instead of asking again and again |
| `ohand wait --name <name>` | Waiting until [one element on the screen](#one-element) changes |
| `ohand hook add <event> -- <program>` | Running a program every time |

## Wait and hooks

| Event | Meaning | Noticed today |
| --- | --- | --- |
| `control.taken` | The owner took control | Yes |
| `control.returned` | The owner gave control back | Yes |
| `request.waiting` | You [asked for something by voice](../guides/ask-by-voice.md), and it waits for an agent. Only for hooks and for agents that you chose, not for `ohand wait` | Yes |
| `invitation.used` | An agent logged in with an [invitation](../access.md#invite-an-agent). Only for hooks | Yes |
| `invitation.reused` | An invitation came back, and the login it gave has ended. Only for hooks | Yes |
| `screen.state` | Something else is [known about the screen](state.md), from what commands and agents read. When something is unknown for a moment, that is no event | Yes |
| `app.changed` | Another app or the Home Screen came to the front | [While the iPhone tells](#what-the-iphone-tells) |
| `screen.changed` | Something on the screen changed, in an app that is not protected | [While the iPhone tells](#what-the-iphone-tells) |
| `orientation.changed` | The screen turned | [When something reads the screen](#orientation) |
| `phone.locked` | The iPhone was locked | [While the iPhone tells](#what-the-iphone-tells) |
| `control.lost` | There was no connection to the iPhone for 10 seconds, or it did not answer over an open one for 60. A shorter break is no event | While there is a connection |

`iphone_wait_event` lists all of them that are not only for hooks.

```sh
ohand wait control.returned --timeout 300
ohand wait app.changed --timeout 30 --json
ohand hook add control.taken -- say "You have the iPhone"
ohand hook list
ohand hook remove 1
```

**Silence does not mean that nothing changed.** `wait` says which it was:

| Outcome | Meaning | Exit code |
| --- | --- | --- |
| `came` | It happened while you waited. The `event` is missing when nobody saw when | 0 |
| `already` | It was so before you asked. For `control.taken`, `control.returned`, `phone.locked` and `control.lost` | 0 |
| `timed_out` | Nothing was noticed in this time | 6 |
| `unknown` | Nobody can tell. It mostly comes at the end, when `ohand` could not hear the iPhone all the time, or when the owner took control again in between, maybe after returning it for a moment | 4 |

What happens between two calls can be missed. Look at the screen before you rely on it.
One agent can wait 4 times at once, and all agents together 24 times. Further calls get an error at once.

A hook gets the event as one line of JSON on its standard input:

```json
{"v":1,"seq":1,"at":"2026-01-02T03:04:05.678Z","type":"control.taken"}
```

- `seq` grows by one with every event, also with those of other kinds. The `event` of `ohand wait` and `iphone_wait_event`
  has no `seq`.
- It never holds typed text or anything that is written on the screen. Only `app.changed` names an app, and never one
  that you protect.
- Only the owner adds hooks, on this computer. MCP has no tool for it. A program that runs as your user can add one too.
- **A hook can run late**, for example 20 seconds after the event when others are slow. Look at `at`, or check how things
  are now. Whether it gets the name of an app goes by your rules at the moment it starts.
- A return that lasts less than 0.2 seconds can run no hook.
- No shell reads the command. The program starts in your home folder, and what it prints is thrown away.
- It gets no other environment variables of `ohand`, because they may hold keys and passwords. It only gets `PATH`, `HOME`,
  `TMPDIR`, `LANG` and `LC_*`. On Linux it also gets `DISPLAY`, `WAYLAND_DISPLAY`, `DBUS_SESSION_BUS_ADDRESS` and
  `XDG_RUNTIME_DIR`, which `notify-send` needs. On Windows it gets `Path` and the usual system and user folders.
- At most 6 hooks run at the same time, and each is ended after 10 seconds. There can be 20.
- **A slow hook for the screen holds up no other.** At most 2 of the 6 are for `app.changed`, `screen.changed`,
  `screen.state`, `orientation.changed` and `phone.locked`. While such a hook runs, it is not started again. When it ends, it
  only gets the newest event that came meanwhile, so a gap in `seq` is normal. The other 4 places are for all other events,
  and each of those events starts its hooks.
- When a hook ends, everything that it started is ended too. The same happens when `ohand serve` stops or its terminal is
  closed. On macOS and Linux, a program that leaves the process group of the hook goes on. When `ohand` is killed with
  `SIGKILL` there, running hooks go on too.
- Hooks run apart from everything that stops an input, so a slow one does not delay `ohand take`. When too many events
  come at once, some are left out with a warning.
- **Hooks only run while `ohand serve` or the connection of the commands is open.** With neither, `ohand take` runs no hook.
  `ohand wait` for `control.taken` and `control.returned` needs neither. For the others it starts no connection either. It
  waits until there is one, and says `unknown` at the end.

While `ohand serve` runs, `ohand events` only shows who has control, with the same four fields that a hook gets, and
[questions in the terminal](#questions).

## What the iPhone tells

An agent with read permission can use `iphone_wait_event` for `app.changed` on an existing idle connection.
While it waits, the server can subscribe to app notifications without starting video or input. Concurrent waits share
the subscription. It asks once for the process list and lock state, then checks the lock after a change settles.
It does not poll for the foreground app. The connection still has its usual keepalive. An app wait on this subscription
does not count a later command's answer or a replacement subscription as its notification.
The last waiter leaving asks the phone to stop. A hook or `ohand wait` alone does not start this subscription.

When a stream opens the first notification channel, the first clear foreground sets the baseline.
An unclear list leaves it pending. A difference from an earlier query alone does not trigger
`app.changed`. A wait that spans startup can return `unknown`.

Starting or stopping a screen stream can replace the notification channel. A wait stays on its original channel
and may return `unknown` at its deadline. Start another wait for the new channel. Ending a wait leaves an active
stream alone. Changes during a handoff can be missed. If no subscription is available, a command may still
reveal a change. A running stream keeps its usual checks.

```json
{"v":1,"seq":7,"at":"2026-01-02T03:04:05.678Z","type":"app.changed","place":"app","app":"com.apple.calculator","after_input":true}
```

| Field | Values | Meaning |
| --- | --- | --- |
| `place` | `app`, `home` | Only for `app.changed`: what is in front now |
| `app` | bundle ID, `hidden` | Only for `app.changed`. `hidden` when you protect the app, or when somebody [logged in](../serve.md#logins) to it and it is not shared. Only the agent that logged in gets the name. Missing on the Home Screen |
| `after_input` | true, false, `unknown` | Whether `ohand` sent an input in the 3 seconds before. `unknown` when nobody saw when it happened and an input could have been in these 3 seconds |

- **They can be missed.** The usual input stream ends about 30 seconds after the last input. A picture can start it too.
  Outside that window a command may reveal a change. The separate app subscription can miss changes during startup,
  during a service interruption or while changes settle. Silence on that subscription yields `unknown`. No wait
  guarantees continuous coverage or exactly one delivery.
- **They can be late.** The iPhone may tell about another app up to 2 seconds after it came. So `timed_out` can miss what
  happened in the last 2 seconds.
- **`after_input` is no proof.** An input of `ohand` may not be the cause of what comes right after it, such as an app that
  a notification opened. An app can also take longer than 3 seconds to react.
- Between two protected apps, nothing is told. `screen.changed` is not told in a protected app or in one that `hidden` stands for, on the lock screen or while
  the app switcher may be open. A wait for it ends with `unknown` then.
- While you have control or a password is typed, none of them is told. What you did meanwhile is not told afterwards.
- Unlocking is no event. When the same app is in front after that, `app.changed` does not come either.
- `screen.changed` comes once the screen is still again, or after it moved for a second, and at most about once a second. It
  does not say what changed, and a small change can be missed. A screen that never stops moving gives only one.
- A command that finds the connection lost says so itself. A hook for `control.lost` may not run then, because the
  connection of the commands can end before the 10 seconds are over. `ohand wait` and `ohand serve` still tell it.
- **An iPhone that answers but does not let `ohand` in is not lost**, for example while it stays locked after a restart. After 10
  seconds without a connection, a wait for `control.lost` then ends at once with `unknown`, and no hook runs.

**How it was tested:** only with a pretend iPhone.

## Orientation

```json
{"v":1,"seq":9,"at":"2026-01-02T03:04:05.678Z","type":"orientation.changed","from":"portrait","to":"landscape_left"}
```

`from` and `to` are `portrait`, `landscape_left`, `landscape_right` or `upside_down`, as in [`ohand state`](state.md#json).

- **It comes only when a command or an agent reads the screen**, such as `ohand screen` without `--image`. `ohand` does not ask
  the iPhone for it otherwise. So it can be late, and a turn there and back between two readings is missed.
- A wait for it never says `timed_out`. Without the event it ends with `unknown`.
- The first orientation that is known is no event. The same after you had control, or changed the protected apps.
- It is not told in a protected app, nor in one that somebody [logged in](../serve.md#logins) to. **Unlike `screen.changed`, the
  agent that logged in does not get it there either**, but it sees `orientation` in the state. In the next app, `from` is
  what was told before the hidden one.
- In landscape, a tap or swipe on something found by name or in a reading is still refused with `landscape`. **A tap at a
  place in a picture is not refused** on a real iPhone, and where it lands was not checked.

**How it was tested:** only with a pretend iPhone. Which way `landscape_left` is on a real one was not checked.

## One element

```sh
ohand wait --name Wi-Fi --value on --timeout 300
```

This waits until what has exactly this name in `ohand screen` changes. It sends no input, and other commands and agents use the iPhone
meanwhile. For example, the owner turns on a switch by hand, and your script goes on after that.

- `--type switch` narrows it down, and `--number 2` takes the second one with this name. A `search_field` or a `text_field` needs no name.
- `--value on` or `off` is for a switch. For everything else, give exactly the value that `ohand screen` shows. Other changes do
  not end the wait then.
- Without `--value`, another value, another state of a switch, or turning grey counts as a change. Moving on the screen does not.

| Outcome | Meaning | Exit code |
| --- | --- | --- |
| `changed` | It changed, or has the value now | 0 |
| `already` | It had the value from the start | 0 |
| `timed_out` | No change was noticed in this time | 6 |
| `left` | Another app is in front, or the element is not on the screen any more. It may have changed before that | 4 |
| `stopped` | Something else ended the wait, and `reason` says what | 1 |

- `ohand take`, a protected app and the lock screen end it as `stopped`. Control that came back meanwhile does not change that.
- It has to be on the screen when the wait begins. Otherwise the outcome is `stopped` with `not_found`.
- **A withheld value stays withheld.** For a password, or anything else that shows `value=withheld`, the outcome is `stopped` with
  `withheld`. Nobody is told whether it changes. Sliders are among these.
- The answer never has the name or the value.
- **In Settings, only the known switches can be waited for**, by the names that `ohand` has for them, once you
  [opened it for agents](../access.md#protected-apps). For everything else there the outcome is `stopped` with `not_found`,
  whether it is on the screen or not. It also ends with `stopped` and `protected` about 5 minutes after your script opened
  Settings, or you ran `ohand give` there.
- **It can notice a change late.** An iPhone gets slow when its screen is read often. So it looks again
  after 2 seconds, then after longer pauses. In the first 5 minutes no pause is longer than 10 seconds, so your script
  goes on at most about 10 seconds after you turn on a switch. After that the pauses grow to 2 minutes. There is a last
  look at the end.
- When the iPhone tells that its screen moved, the next look can come sooner, but not before half of the pause is over. It
  only tells this for a while after an input or a picture.
- While `ohand serve` runs, `ohand activity` lists every look as `wait`.
- What changes and changes back between two looks is missed.
- Agents of `ohand serve` have no tool for this yet.

**How it was tested:** only with a pretend iPhone.

### A new change in Settings

```sh
ohand wait --guide --name Wi-Fi --value on --timeout 60
```

Use this on the Wi-Fi screen with [Settings access](../access.md#protected-apps) already granted.
Only `changed` lets a script continue (exit 0). The same fully visible switch must go from the opposite
state to `on` or `off` before the deadline. If it starts at the goal, the result is `already` (5).

Keep the iPhone upright and the row in place. Losing the row or leaving Settings ends the wait with
`left` (4). Rotation, an uncertain reading or lost permission stops it (1). There is no last look or
extra time. A pending reading at the deadline gives `timed_out` (6) with reason `timeout`.

This sends no input and does not renew permission to tap. It checks the known row and its position
at each reading. It cannot tell who made a change or what happened between readings.
Tested only with a pretend iPhone.

### Optional focus and speech

With the focus lab and [Settings access](../access.md#protected-apps) already enabled, try
`ohand wait --guide --focus --speak=en --name Wi-Fi --value on`. Use `--speak=ko` for Korean.
Bare `--speak` follows the terminal language and uses English when stdout is redirected.
Listening preferences do not enable speech for this command.

- In a terminal, use `--speak` with an installed voice for the requested language. This needs
  `say` on macOS or eSpeak NG or eSpeak with stdin support on Linux.
- Without speech, supply a dedicated writable nonblocking pipe or socket for stderr on Unix.
  It receives one `ready` line. Read the final result from stdout. Files and terminals cannot
  receive this line. Windows does not support the ready signal. Plain `--guide` needs no cue.

The command asks for focus at most once and never presses the switch. It cannot confirm a visible
border. It signals readiness only after finding the same switch at its starting value again.
A change before the first check after the cue can give `already` (5). Leave the setting as it is.
Revoking Settings access ends the wait even if access returns. Turning off focus ends a focused wait.

With speech, JSON adds `observation` (the outcome before the final announcement) and `announcement`
(`completed`, `failed`, `interrupted` or `not_attempted`). The final status can take up to four
seconds after observation stops. A voice can receive words before a failure or interruption.
Completion cannot prove anyone heard them. Check the final outcome and exit code before continuing.
Never repeat a press because speech failed. Tested with a pretend iPhone and voice on macOS.

## Taps and batches

`Control::events` in the [Rust module](../guides/open-connection.md) reports taps, batches and lost control as they
happen. Subscribe before you send an input, because earlier events are not repeated.
When `ohand serve` is off, `ohand events --json` prints the same objects.

Every subscriber to the same `Control` can see the app ID the caller supplied, even before a check or
when the input is refused. They also receive the reason passed to `hand_over` in `control.taken`.
Use a short code such as `taken_over`. Leave out app IDs, field contents and other private details.
MCP waits and hooks receive separate notices without these values.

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

## Whole commands

`ohand events` also tells about each command as a whole, such as a tap, a swipe, typed text or all steps of `run`:

| `type` | Meaning |
| --- | --- |
| `command.started` | It has its turn |
| `command.done` | It was sent. This does not prove what the app did |
| `command.refused` | Your rules or the locked iPhone were in the way. Also for commands that only look |
| `command.failed` | Nothing was sent |
| `command.partial` | The first steps were sent, and the rest was not |
| `command.unclear` | Nobody knows if it arrived |

`reason` is a code. `ohand help results` lists them all. `input`, `state` and `app` are null. What agents do through `ohand serve` is not in here.
At the end of a command, `labs` lists the [unfinished features](../cli.md#labs) that it used. It is missing when there were none.

## Questions

When a command waits for the owner's answer in a terminal, `ohand events` tells it, also while `ohand serve` runs:

```json
{"v":1,"at":"2026-01-02T03:04:05.678Z","type":"question.asked"}
```

- **It is no answer and no permission.** It only means that somebody has to look at the terminal.
- It does not say what is asked, which command asks, or about which app. It has no `seq`.
  So read the question in the terminal before you answer. You may not have started that command yourself.
- Nothing tells how the question ended or that it did.
- It comes for the questions of `do`, `preset`, `skill`, `note`, `zone`, `vault`, `links`, `update`, `approve` and
  `setup`. It also comes when `ohand use` asks which of several devices with the same name to save.
- Questions that follow each other at once can be told as one. One that is open when `ohand events` starts is told too.
- Hooks, `ohand wait` and `iphone_wait_event` do not have it, so no agent of `ohand serve` is told. A program that runs as
  your user can read it, like all of `ohand events`.

## Spoken

```sh
ohand events --speak
```

The computer says "Working", "Done", "Partly done", "Failed", "Unclear", "Refused" with a reason, and who has control. When a
command [asks you something](#questions), it says "There is a question. Answer it in the terminal." It never says the
question, the name of an app or typed text.

- In a terminal it speaks Korean when the computer is set to Korean, and else English. `--speak=ko` and `--speak=en`
  choose. What it prints stays English, and so does `--json`.
- Without a Korean voice it says so once in the terminal and speaks English. On Linux it cannot know that.
- If a command is refused because the iPhone is locked, it asks you to unlock it. When the connection breaks or the
  iPhone stops answering, it asks you to run `ohand status`. Silence alone does not tell you why.
- Commands never wait for the voice.
- What ends within a second, or while the voice still speaks, is told together, like "3 done."
- A refusal, a change of control and a question cut in at once. The same refusal is not repeated within 5 seconds, and
  neither is a question. A question that was cut off is said again.
- `ohand` only stops its own words. With `spd-say` it cannot, so there it finishes its sentence first. Refusals, changes of
  control and what went wrong can interrupt a screen reader there. "Working" and "Done" are left out while it speaks.
- When the voice does not work, a warning comes once in the terminal.
- It is off unless you ask for it, or said that you [listen to the screen](../cli.md#output-for-screen-readers).
  `--no-speak` keeps it quiet then. It ends with Control-C or when the connection is closed.
- It uses `say` on macOS, `spd-say` or `espeak` on Linux, and the voice of Windows.
- While `ohand serve` runs, it says who has control and what agents do, like "An agent tapped." or "Agents typed 3 times."
  It never says the name of an agent or an app, typed text or anything from the screen. It does not tell when an agent
  looks at the screen. It says when something was not sent, and when a finger may still be down.
  This comes from the activity log, after each action has ended.

**How it was tested:** only with a pretend iPhone and a stand-in for the voice, without sound. Not yet with a real voice.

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

This `app.changed` is another object than the one for [hooks and waiting](#what-the-iphone-tells). It only comes while an input runs, and only when the iPhone tells about its apps by itself. An app that your own
last tap opens does not cause it.

## An earlier test

An earlier version of `seen` ran on a real iPhone and was sometimes wrong. With the current rule, single
taps in Calculator and Settings showed `seen` 86 to 231 ms after the lift, and none showed it wrongly right at the lift.
In another app with a list, one tap stayed at `sent` and one was `seen` after 308 ms. Other iPhones were not tried.
