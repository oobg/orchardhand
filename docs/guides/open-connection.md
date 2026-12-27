# Keep one connection open

The Rust module `orchardhand::control` keeps one connection to the iPhone and checks each input before it goes out. Use
it when you write a program. The [commands](../cli.md) and the [MCP server](../serve.md) of `ohand` use it too.

What it does:

- A connection opened on Wi-Fi can go on when the iPhone changes to cellular data, where iOS refuses new ones. A test
  build did this for about 3 minutes.
- An input goes out only when the app you named is in front and the iPhone is unlocked.
- Each input ends as [sent, not sent or unknown](../reference/results.md), and an unknown one is never repeated.
- Text is typed with keys in Korean and English, without the clipboard and without a paste prompt.

It connects over Tailscale only.

## Try it

The example reads one command per line. [Pair the iPhone](../start/connect.md#3-pair-for-tailscale) first.

```sh
export OHAND_HOST=<iPhone Tailscale IP>
export OHAND_PAIRING_FILE=~/iphone.plist
cargo run --example control
```

Then type, for example:

```text
connect
open com.apple.calculator
capture now.png
tap com.apple.calculator 0.15 0.7
```

**`capture` counts as your word that you looked.** Open `now.png` and check that nothing covers the app before you type
the next line. Any other word, such as `help`, prints all commands.

## Look before each input

A real iPhone does not say when Control Center covers an app. So the module sends a touch or key only if you name a
capture (`seen`):

- It has to be the newest capture and at most 60 seconds old.
- It is good for one request. To tap several times on one screen, use a [batch](batches.md).

After an unknown result, touches, keys and text wait until you capture or read the screen.

Control Center can still open in those 60 seconds, and then a tap can flip a switch.

## Move between apps

Opening an app, `Control::go` and the Home and Lock buttons need no capture, also after an unknown result. They are
refused while the iPhone is locked.

| `Control::go` | In the example | What it does |
| --- | --- | --- |
| `Go::Home` | `go home` | Goes to the Home Screen |
| `Go::Back` | `go back` | Opens the app that this connection saw in front before |
| `Go::Recents` | `go recents` | Opens the app switcher. Nothing confirms that it is open |

An app that you opened by hand may be unknown to `Go::Back`.

## What was tried

| On one real iPhone | Only with a pretend one |
| --- | --- |
| App in front, lock state, captures, opening an app | Volume buttons, single keys other than Return |
| Single taps, batches of taps on points, swipes between two points, the Return key | Double taps, long presses |
| Home button, app switcher | Pressing Home again when the first press only closed the app switcher |
| Scrolling, once each way | Finding elements by name |
| Typing Korean and English | Stopping and closing while an input runs |

Going back worked on a real iPhone in the test build of [#23](https://github.com/oobg/orchardhand/pull/23).

Some checks were added after the tests on the real iPhone. The [record](../spec/sources-control.md) has the
numbers and what is still assumed.

## When the iPhone hides the app in front

With Developer Mode off, an iPhone does not say which app is in front. The module then refuses every touch, key and
text. Turn Developer Mode on again.

## Foreground updates during typing

For Rust devices, start `Device::fronts` before typing. Publish the verified
foreground and keep the same channel. Preserve `since` while the app stays
in front. A late channel or the first update on an empty channel can stop
even a valid entry. A latest value can hide a switch and return. For history,
keep a separate `FrontLog` per source, record every change including returns,
and expose it through `front_revision`.

After a stop, wait for pending keys and check the app, field, selection and
text. Enter only what is missing. The clipboard may already have changed.
Check `Typed::returned` and the submission state before pressing Return.
