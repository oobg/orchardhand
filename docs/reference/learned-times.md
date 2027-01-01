# Learned times

`ohand` measures how long each app usually takes on the saved iPhone. `ohand stats` shows it:

```text
com.apple.calculator  opens after: 900 ms, slow 1400 ms, measured 12 times
com.apple.calculator  changes after a tap: 180 ms, slow 230 ms, measured 40 times
com.apple.calculator  is still after a tap: 450 ms, slow 700 ms, measured 38 times
```

The numbers above are made up. A running connection [learns from repeated inputs](#what-gets-faster) separately.
The saved summaries describe past runs. They cannot authorize an input or shorten a safety check.

After the apps come your tasks, which are [your presets](../cli.md#your-own-presets) and the runs with a name, from `ohand run --name` and `iphone_batch`:

```text
family   preset: 6.2 s now, 9.8 s at first, worked 14 times
morning  run: 4.1 s, worked 3 times
```

## What is measured

| Time | From | Until |
| --- | --- | --- |
| `open` | The iPhone is asked to open an app that is not in front | It says that the app is in front |
| `change` | The finger is lifted | The screen stream shows a change: the event [`seen`](events.md#states) |
| `still` | The finger is lifted | The screen is still again |

- `ohand` only listens to answers that come anyway. It asks the iPhone nothing for this.
- **Failures teach nothing.** A tap that changed nothing, an app that did not open and a result of `unknown` leave no
  time. Neither does anything that took 5 seconds or more, a screen that another input disturbed, or a
  change that began before the finger was lifted, as in a long press.
- So a change that comes later than the second that `ohand` watches is missing. The slow value can be too low for a slow app.
- Taps in a `run` have no `change` and no `still`, because nobody can tell which tap changed the screen.
- Only the iPhone from `ohand use` or `ohand setup` counts, over Tailscale. `--runner` and `ohand serve --fake` are not measured.
- **While `ohand serve` runs, the server measures**, both your commands and what agents do. The list does not say who used
  an app. The steps of `iphone_batch` count like those of `run`.

For a task:

- **Only a task that worked counts**, from its turn to its answer. The time that you take to answer a question in the terminal
  does not count, and neither does `ohand do --walk`.
- From the 6th time on, the middle one of the last 3 is beside the middle one of the first 3. Before that there is only one time.
- A faster task does not prove that `ohand` got faster. The app, the network or a longer text can change it too.

## What is stored

One file on this computer, `times.json`, that only your user can read. For each app it has the bundle ID and, for each
kind of time, three numbers: how many were measured, the middle one and a slow one.

- **Never** typed text, names on the screen, messages, places, pictures, addresses or anything that identifies the iPhone.
- **No protected app.** One that you protect later is removed at the next look or the next measurement.
- **The list shows which apps you and your agents used through `ohand`.**
- At most 100 apps. The one that was not used for the longest time goes first.
- The numbers are estimates that move with each new time, so no single time is kept. The slow one rises at once and falls slowly.
- The file is for one iPhone. Saving another one, or another address, with `ohand use` or `ohand setup` deletes it.
- The file has no app versions. After an update the numbers follow slowly. The live connection checks versions separately.

A second file, `task-times.json`, has the times of the tasks:

- For each one its name, a count, at most 6 times in tenths of a second, and for a preset a mark that tells its steps from others.
  **No step, no value and no app.** The names are the ones that `ohand preset list` and `ohand runs` show already.
  A run that `ohand runs` has forgotten goes away with the next new name of a run.
- With other steps, a preset begins again. A preset that you remove leaves nothing.
- At most 100 presets and 100 runs with a name. The one that was not used for the longest time goes first.
- It is a history too, so nothing is kept while the [history](../cli.md#history) is off. `ohand history clear` and
  `ohand history off` delete it, and so does everything that deletes the other file.
  A preset or named run that starts with history off, or is still running when you clear or turn off history,
  adds no time even if history is on when it finishes.

`ohand forget` deletes both files, and what is being measured at that moment is not written any more. The next use of an app
is measured again. `ohand stats off` deletes both files and stops measuring, until `ohand stats on`. Both work at once, also
while the server runs. Agents have no tool to read the times.

If a file cannot be deleted, neither of the two saves another iPhone, and they say why. Otherwise the times of one iPhone
would count for the other.

## Fixed keypad

With history and statistics enabled, `ohand taps --open Calculator` can learn one complete
portrait keypad. The owner-only file `fixed-layout.json` holds the bundle ID, orientation, screen
width and height, allowlisted button names and coordinates, flags for the localized root and
bounds feed, the top edge of the fixed keys, and a checksum bound to the app build, video
geometry and keypad pixels. The number above the keys is excluded. It contains no display text,
device identifier, network address, app version or image. The worker excludes fields, ambiguous
or covered keys, disabled controls, labels that require confirmation and the top 8% of the screen.
It does not learn protected apps. `ohand forget`, `ohand stats off`, `ohand history clear` and
`ohand history off` remove the file.

The first monitored launch from Home on a new connection can use the record. The app version
check runs during the animation. A missing or late answer, a checksum mismatch, a change of
video geometry or keypad pixels, or a break in monitoring prevents reuse. Older records without
these checks need one complete keypad reading before reuse. C and AC can replace each other
silently. Every spelling of both keys stays out of
the file. On iPhone the worker ties the learned size in points to the same app version, portrait
direction and video dimensions. The decoder and app pixels must stay the same during selection. It checks the settled foreground and requires
a new lock heartbeat, direction response and matching video after permission. An independent report
of logical bounds, when available, must also agree. After a Home timeout, a record learned
without that report retains only the screen dimensions and orientation. The next launch
reads the keys again and stops before contact if the bounds changed. See the
[launch checks](../spec/sources-control.md#opening-an-app-and-tapping-its-buttons).

## What gets faster

An ordinary named tap can reuse a delivered screen, and consecutive taps can reuse the same button.
An unambiguous Calculator keypad also supports different arithmetic keys in sequence, including in
[`ohand taps`](../cli.md#tap-several-buttons) and named steps of a batch. This separate in-memory
selection lasts only while the same reader, protection rules, listener, foreground and layout agree. It needs no
saved history. A gap in an active video stream, a possible local touch, an app or lock event and
handover invalidate it. Video movement also invalidates a selection during a
[Calculator sequence](../spec/sources-control.md#opening-an-app-and-tapping-its-buttons).
Fast taps and point taps exclude the top 8% of the screen because a notification can be absent from the
accessibility tree. See [tap by name](../cli.md#tap-by-name) for checks and limitations.

On one connection, ordinary taps by name and picks from a list can get faster without saving a preset. After two
successful single taps with a change seen in the screen stream, the next matching request tries the button's index
in a **new quick reading**. The button must still have the requested name, be unique, enabled and in the same
layout on the same size screen. A mismatch discards the hint and runs the usual lookup on that reading. A refusal,
a lost tap or an unknown result cannot teach a shortcut or trigger a second press.

- After the first named tap, a later tap can start a background check for app versions if needed. A successful
  lookup lasts five minutes. Until it has a current list, it uses the ordinary route. A changed list clears the hints.
  Some system apps have no version in the list. Their hints last only on this connection and still require the same screen.
- Portrait and the two landscape directions each have their own button hints. The same name in the same frame
  after a half turn still needs a fresh match. An unknown direction supplies no hint.
- For a learned button the wait for a still screen can fall from 300 ms to 150 ms. It follows the slower observed
  change time with a margin. It only starts after the actual change and a still screen. The full second for late
  changes and the retry of a stale result still apply. After repeated successful launches, the first checks for
  arrival can be closer together. The deadline stays the same.
- Without live video or a reconciled event listener, learning a button initially needs two fresh matching readings. The second comes
  after preparing the input, so a notification or Control Center appearing over the button can stop the tap.
  Mandatory repeat checks for risky buttons, the app in front, orientation, overlap, notification cover and the
  owner's permission still apply. The owner still has to approve a saved routine.
- Memory is limited to 64 button hints and 64 launch estimates. It uses per-process comparisons, indexes and times.
  It saves no new file, screen, message, label or typed text. A different caller, handover or reconnect starts over.
  `ohand forget` and clearing history invalidate earlier hints on the next input. Turning off statistics or history
  also disables learning.

### How to measure it

Run `cargo test --locked --lib -- practice::tests tree::service::tests --nocapture` for repeatable tests with a
pretend iPhone and a simulated clock. On Windows, a named tap through `Wait::Drawn` took 604 ms before learning
and 464 ms afterwards with a 140 ms change and 80 ms settling time. With 150 ms between commands and a simulated
100 ms setup per socket, three reads used three distinct connections and waited 100 ms in total for setup.
Back-to-back reads may still wait for each new connection. These timings exclude any subsequent read or screenshot.
Real iPhone timings and comparison with VoiceOver still need measurement.

### Earlier measurements on an iPhone

On an iPhone 13 Pro Max, ten taps on a button in Calculator with a picture of the result, in a debug build:

- The fixed second before the picture counts cost nothing in any of them. The picture alone took 2.6 to 2.9 seconds, so the second
  had passed.
- The wait until the screen was drawn took 0.4 to 0.5 seconds in nine of them, of 8.5 to 8.9 seconds for the command. A shorter
  one could give you a picture from before the tap.
