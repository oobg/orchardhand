# Learned times

`ohand` measures how long each app usually takes on the saved iPhone. `ohand stats` shows it:

```text
com.apple.calculator  opens after: 900 ms, slow 1400 ms, measured 12 times
com.apple.calculator  changes after a tap: 180 ms, slow 230 ms, measured 40 times
com.apple.calculator  is still after a tap: 450 ms, slow 700 ms, measured 38 times
```

The numbers above are made up. **Nothing uses these times yet**, and this was only tried with a pretend iPhone.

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

`ohand forget` deletes the file, and what is being measured at that moment is not written any more. The next use of an app
is measured again. `ohand stats off` deletes the file and stops measuring, until `ohand stats on`. Both work at once, also
while the server runs. Agents have no tool to read the times.

If the file cannot be deleted, neither of the two saves another iPhone, and they say why. Otherwise the times of one iPhone
would count for the other.

## How it will be used

**Planned, not built** ([#82](https://github.com/oobg/orchardhand/issues/82)). It changes the control module, where other
work is going on.

1. **A learned time only changes how long a wait is, and only makes it shorter.** It never skips a look at the screen.
   The wait is the slow value and half of it again, but never more than the fixed wait of today. It counts from 10
   measurements on.
2. **It never touches a safety check.** The app in front, protected apps, the lock, a still screen before a picture or a
   second tap, and how long a picture counts stay as they are.
3. **A shorter wait never claims more.** If no change was seen by then, the tap ends as `sent` and not as `no_change`.
4. **It gets careful again by itself.** After a tap without a change, a change that comes too late, an app that is not in
   front or an `unknown`, that time of that app is deleted. The fixed wait is back until there are 10 new measurements.
   To notice a late change, the screen stream is still watched until the fixed limit of today.

| Wait today | With a learned time |
| --- | --- |
| Up to 1 second for a change after a tap | `change` |
| 1 second after opening an app, before the picture | `still`, once it is measured after opening too. The screen still has to be still |
| Up to 1 second for the screen to be drawn, before the picture after a tap | `still`, in the same way |

There is no wait to shorten for `open` yet, because an app counts as open as soon as the iPhone says so.
