# Learned times

`ohand` measures how long each app usually takes on the saved iPhone. `ohand stats` shows it:

```text
com.apple.calculator  opens after: 900 ms, slow 1400 ms, measured 12 times
com.apple.calculator  changes after a tap: 180 ms, slow 230 ms, measured 40 times
com.apple.calculator  is still after a tap: 450 ms, slow 700 ms, measured 38 times
```

The numbers above are made up. **No wait uses these times** ([why](#why-no-wait-uses-them)), and this was only tried with a pretend iPhone.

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
- The version of the app is not stored, because `ohand` does not read it yet. After an update the numbers follow slowly.

A second file, `task-times.json`, has the times of the tasks:

- For each one its name, a count, at most 6 times in tenths of a second, and for a preset a mark that tells its steps from others.
  **No step, no value and no app.** The names are the ones that `ohand preset list` and `ohand runs` show already.
  A run that `ohand runs` has forgotten goes away with the next new name of a run.
- With other steps, a preset begins again. A preset that you remove leaves nothing.
- At most 100 presets and 100 runs with a name. The one that was not used for the longest time goes first.
- It is a history too, so nothing is kept while the [history](../cli.md#history) is off. `ohand history clear` and
  `ohand history off` delete it, and so does everything that deletes the other file.

`ohand forget` deletes both files, and what is being measured at that moment is not written any more. The next use of an app
is measured again. `ohand stats off` deletes both files and stops measuring, until `ohand stats on`. Both work at once, also
while the server runs. Agents have no tool to read the times.

If a file cannot be deleted, neither of the two saves another iPhone, and they say why. Otherwise the times of one iPhone
would count for the other.

## Why no wait uses them

The plan was to end the waits after a tap sooner. **It was measured and not built.** With an iPhone 13 Pro Max, ten taps on a
button in Calculator with a picture of the result, in a debug build:

- The fixed second before the picture counts cost nothing in any of them. The picture alone took 2.6 to 2.9 seconds, so the second
  had passed.
- The wait until the screen was drawn took 0.4 to 0.5 seconds in nine of them, of 8.5 to 8.9 seconds for the command. A shorter
  one could give you a picture from before the tap.
