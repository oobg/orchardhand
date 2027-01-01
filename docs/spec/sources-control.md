# Control module: sources

`src/control/` and `src/image_restore.rs` were written from the sources below only. The source, documentation, issues and pull requests of similar tools were not opened.

## Sources read

| Source | What was taken from it |
|---|---|
| [Device control specification](device-control.md) | Features and acceptance criteria |
| [Observations on a real iPhone](../observations.md) | How the app in front is reported, the key order of the 2-set Korean keyboard, Control-space, the lost space, how long a connection stalls before it goes on |
| The section on [restarts](../observations.md#restart) in the observations | Only one connection to the image service at a time, the signature that stays, the refusal while locked, 71 seconds |
| `src/`, `tests/` and `runner/` of commit 84289b0 | Connecting over Tailscale, the screen stream, the clipboard, and that carriers use `100.64.0.0/10` too |
| [idevice](https://github.com/jkcoxson/idevice) 49e95846 | Touch reports, making and removing a virtual keyboard, listing and opening apps, captures, asking for the running processes, reading lockdown values, checking and mounting the image, how errors of the image service are converted (`lib.rs`), that dropping a stream closes it in the background (its library `jktcp`), showing the Developer Mode menu (`amfi.rs`), the note that input only works with a screen stream, the English key codes and the drag interval in `tools/src/hid.rs` |
| jktcp 0.1.8 | A service connection breaks after 5 retransmissions, and the tunnel stays. Its task does what it is told one after the other and writes the end of a service to the tunnel before its next answer (`handle.rs`, `adapter.rs`) |

The layout of the 2-set Korean keyboard and the arithmetic of Unicode Hangul syllables come from general knowledge of public standards (KS X 5002, Unicode section 3.12). Tests check them against `dkssud` → `안녕` ("hello") and `wifi` → `쟈랴` (no word) from the observations.

Some comments in idevice mention the names and behavior of other tools. Those tools were not opened.

## Confirmed on a real iPhone

Tested on 2026-12-24 with one iPhone, a Korean and an English keyboard, over Tailscale. Text went into the search field of Settings and was checked with captures.

| Test | Result |
|---|---|
| The answer of `runningProcesses` | It has `foregroundRunning` and `bundleIdentifier`. On the Home Screen too, `SpringBoard`, `AccessibilityUIServer` and `InputUI` are said to be in front. On a Home Screen with widgets, `WidgetRenderer_Default` (`com.apple.chrono.WidgetRenderer-Default`) is there too (seen on an iPhone 13 Pro Max) |
| Keys sent with `IndigoHidClient` | English letters go in, even when the screen shows the Korean keyboard. Longer gaps between the keys, or changing the keyboard with the globe key, made no difference |
| A virtual keyboard made with `create_main_keyboard` | Types with the chosen keyboard. While it is attached, the keyboard on the screen is gone, so the text field moves |
| A space pressed within about 1 second after Control-space | Lost several times. Letters are not lost. A space pressed 2.5 seconds later is not lost |
| `까닭 앉아 ㅋㅋ Wi-Fi 1+2=3! 값` ("reason, sit, haha, Wi-Fi 1+2=3! price"), `1 더하기 2는? ab 한글` ("what is 1 plus 2? ab Hangul") | Entered once each, and exact |
| Killing the program while it types | No key stays pressed, and the keyboard on the screen comes back by itself later (once within 20 seconds) |
| Taps, Wi-Fi | All 4 in Calculator and all 19 in Settings arrived |
| Scrolling the list in Settings | Moved once each way, and no item was pressed |
| A locked iPhone | The process list looks the same as on the Home Screen. `PasswordProtected` in lockdown is `true` when locked and `false` when unlocked |
| Opening and closing Control Center once over Settings and once over the Home Screen | Neither the app in front, nor the names and number of the running processes, nor any lockdown value changed with it |
| `com.apple.coredevice.feature.getlockstate` | The iPhone lists this feature, but answers that it is not implemented |
| Developer Mode off, with the image mounted | Captures, a request to open an app and one tap work. The app in front cannot be read, because the service is missing (`ServiceNotFound`). The tap used a test build that checks a capture instead of the app in front |
| Restoring the image automatically after a restart, unlocked | Tried once, and it worked. 23 seconds from finding the image to mounting it (2.3 for the signature, 17.6 for the upload). 27.6 seconds in all until the services were seen running |
| 16 taps of 65 ms each in Calculator | Each arrived exactly once |
| Asking an iPhone without a saved signature for its signature | It answers `InternalError` with `Failed to find a cached manifest`, not `NotFound` |
| Mounting the image after a restart with Developer Mode off | iOS refuses with `Developer mode is not enabled.` The [observations](../observations.md#restart-with-developer-mode-off) have the steps |
| Asking `com.apple.amfi.lockdown` to show the Developer Mode menu | Sent once over Tailscale, and it answered with success. Developer Mode stayed off. Whether the menu appeared is not confirmed yet |

On the same day, the typing speed was measured in Notes on an iPhone 13 Pro Max (iOS 27.2.1, with English, Korean and emoji keyboards). The build was changed for measuring.

| Test | Result |
|---|---|
| 8 ms per key, keyboard removed 5 seconds after the last key | No wrong letter in four Korean lines with 371 characters |
| Keyboard removed within 1.5 seconds after the last key | Almost every time, letters came apart in one or two places ("니다", an ending of many sentences, became "닏ㅏ"). Longer presses and pauses did not help |
| How fast the iPhone writes letters | An estimated 18 to 36 ms per press. That is slower than they are sent, so they pile up |
| Waiting 35 ms per press plus 0.5 seconds before removing the keyboard | No letter came apart in 12 mixed lines |
| The first letter 50 ms after attaching the keyboard | Not lost in 20 or more inputs |
| Lowercase English letters at the start of a sentence | Become "Https" or "HTTPS". Pressing the left Shift once first keeps them lowercase. After `. ` or `! ` within a text this is not corrected |
| While the emoji keyboard is open | `StickerPickerService` is added to what is in front, and English goes in instead of Korean |
| Switching the keyboard with Caps Lock while letters are still piled up | The letters after it go in with the other keyboard. Control-space is assumed to do the same, so the keyboard is switched only after those letters are done |

On 2026-12-25, the same iPhone was used to find a faster change of keyboard. Notes changes `#1024-7`, `...` and straight quotes by itself, which is not counted.

| Test | Result |
|---|---|
| A letter 0 to 1.2 seconds after Control-Space | Always went in with the new keyboard (16 of 16) |
| The first space 0 to 1.2 seconds after Control-Space | Always lost (16 of 16). It was not lost after 2 seconds (once) |
| One or two extra spaces right after Control-Space, to be lost instead of the real one | Did not help. The extra ones never appeared, and real spaces were still lost in each of 24 texts with six changes |
| Letting go of Control or Space first, 30 to 50 ms apart | The same spaces were lost (12 texts) |
| Letters and spaces 0 to 0.8 seconds after Caps Lock | None lost (31 of 31) |
| Caps Lock for 5 ms, 0 to 150 ms after a letter | Changed the keyboard 2 of 40 times |
| Caps Lock for 5 ms, 200 to 300 ms after a letter | Changed the keyboard 30 of 30 times |
| Caps Lock for 60 ms | Sometimes locked the capitals instead |
| 221 mixed characters with 8 changes in Notes, Caps Lock 0.3 seconds after the last letter was due | 18 of 20 without a mistake |
| The same, 0.4 seconds | 20 of 20 without a mistake. Used since then |
| Pressing Caps Lock once and reading the letters on the screen's keyboard, before the first text | Worked on 3 of 3 connections, and took about 7 seconds more |
| Instead of that, typing up to the first letters after the first Caps Lock and reading the field | The right answer on 7 of 7 connections. The first mixed text of 37 characters took 15.1 to 20.9 seconds in place of 20.4 to 23.0, with the check at the end (3 each) |
| Leaving out one Caps Lock on purpose, the first or the second | Every later change went the wrong way too. iOS made English words of some Korean letters. So `type` says that the field holds something else, and deletes nothing |
| Reading the field right after the first letters | 5 of 18 times the screen was empty for a moment, and typing stopped. Reading again gave the text (12 of 12), once after 3 seconds |
| Leaving out the first Caps Lock before a first word | iOS made the first letter a capital, as in `Dhsmf` |
| Deleting such letters one by one with a look after each, and typing them again | Right in 3 of 3, and took 36 to 39 seconds for 37 characters. In a 4th, one reading took almost 3 seconds, which was over the limit then |
| Backspace after Korean letters | The syllable that is still being put together loses one letter at a time. The ones before it go as a whole. So the field is read again after each round |
| Words, quotes and dots that iOS or Notes changed | `wifi` became `WiFi`, `...` became `…`, straight quotes became curly ones, and `#1024-7` became a tag, which has no text |
| An iPhone where Caps Lock does not change the keyboard | Only tested with a pretend iPhone, because no setting was changed |
| Whether the iPhone tells if Caps Lock is on | The keyboard that `idevice` describes to it has no lights, so there is no way to hear it. Not tried |
| After the keyboard is removed | The keyboard on the screen is the one that Caps Lock changed to |

On 2026-12-26, the same iPhone was used to find why `Hello 안녕 ok` became `HELLO 안녕 OK`. The field was on a web page in Safari
and empty, or the cursor was at the start of a line, and the keyboard was Korean. The page noted each key.

| Test | Result |
|---|---|
| Caps Lock, and Shift with a letter about 10 ms later | The capitals were locked 4 of 15 times. One more time, a letter went in with the Korean keyboard |
| The same, 50 ms later | The capitals were locked (2 of 2) |
| The same, 100 ms later | A letter went in with the Korean keyboard (2 of 2) |
| The same, 200 ms later | No mistake (2 of 2) |
| The same, 300 ms later | No mistake (10 of 10). Used since then |
| Caps Lock, and a letter without Shift about 10 ms later | No mistake (10 of 10) |
| `ohand type`, with Shift about 20 ms after Caps Lock | The capitals were locked (4 of 4). One was a program from before the changes of that day |
| The next text, after the keyboard was removed and connected again | The capitals were not locked any more (3 of 3) |

On 2026-12-26, in a field with several lines on a web page in Safari that has no label: once it held a text, the iPhone told its
name in another way (8 of 8). Both ways show as an empty name, so it was an empty one and none at all, in an order that was not
noted. Its kind, left edge and width stayed the same.

The process list alone cannot detect Control Center. On iOS 27.2.1 it also named the app under a notification
permission prompt. The accessibility reading had a blank app name for both notification and location prompts.

Why spaces get lost is not known. We assume that the notice about the changed keyboard swallows them while it is shown.

On 2026-12-26, with the cursor in the address field of Safari on its start page: once our keyboard was connected, the one on the
screen was gone, the address went down, and 3 buttons and 4 texts of the page showed that had not been in the list before (4 of
4). In the 3 readings where places were noted, everything from before was still there in the same order, and all of the new ones
whose place was told lay at least in part below the upper edge of the address field as it was before.

## Still assumed

These are not stated as facts until they are confirmed on a real iPhone.

| Assumption | What happens if it is wrong |
|---|---|
| Korean key combinations that are not in the checked sentences also behave like the model in `keys.rs` | Other letters can go in |
| On other iPhones too, only the three system screens above are always reported as in front | The app in front is not known, so no input is sent |
| Nothing opens over the app after the last cover check without a layout or app notification | A tap can reach a switch or a permission prompt |
| A capture also shows Notification Center, a lock screen that is unlocked but still shown, and the lock screen of an iPhone without a passcode. None of the three was tested | Input can be sent because it looks like the app behind it or the Home Screen |
| `LookupImage` returns the signature when an image is mounted | It tries to mount an image that is already there, and fails |
| The other times in `Limits`, and the scroll distance | It can be slow or move too little |

## The app in front without Developer Mode

No usable service was found. Of the services that idevice supports, only `com.apple.instruments.dtservicehub` tells the app in front, and an iPhone with Developer Mode off did not offer it. The process list of `com.apple.coredevice.appservice` does not mark what is in front. The log services (`os_trace_relay`, `syslog_relay`) are not used, because one would have to guess the meaning of log lines, and private data of other apps is mixed in. An iPhone that was restarted with Developer Mode off, and so has no image, offered 62 services. None of those that idevice knows tells the app in front. The list with a mounted image was not seen.

**This way only works until the next restart.** A restart removes the image, and with Developer Mode off iOS refuses to mount it again.

## Batches

The batch or script features of other tools were not looked at. This was made from the requirements and the rules this module already had.

The values below are our own choice and were not measured on a real iPhone.

| Value | Why |
|---|---|
| 20 steps per batch, and 120 seconds unless the batch says another time | So that waiting requests are not held up too long |
| 8 short taps per capture on an iPhone that does not tell the app in front | Just enough to press a number pad on the same screen. The limit of 30 seconds stays |

### Quick taps in a row

For a point in an app that relies on a capture, the worker now requests a quick AX dump before arming.
It checks for a visible app name, a confirmed end and a still-valid capture. It discards the dump.
Consecutive single point taps share that check. The listener can veto a later down on a layout change
without another dump. A change that the listener misses can still go unnoticed. This check does not apply
to Home, whose own AX name can be blank, or to devices that already report coverage in the screen reading.

On a real iPhone, one check of the app in front took 1.5 to 2.0 seconds, so waiting at every tap made 6 taps take 14 seconds. Consecutive point taps can overlap those checks. A monitored fixed row (`tap_sequence` or `tap_row`) can run at about 0.1 seconds per tap with no screen reads or direct foreground queries between taps.

| Rule | Value |
|---|---|
| Taps before waiting for another foreground signal | 3 by default (`Limits::quick_taps`). A listener heartbeat can let the row continue |
| Maximum age of the signal used to pace taps | 3 seconds (`Limits::fresh`) |
| Time between taps | 150 ms for point batches by default. A monitored Calculator row assumes a 40 ms gap. Explicit nondefault gaps are preserved |

Heartbeats can still report the old app while an iOS switch notification is delayed. All remaining taps could reach the new app, even a protected one. A heartbeat alone cannot settle a tap mid-row. If a switch stops the row, taps still unconfirmed since the last direct check stay out of `done`. The first has `Outcome::Unknown` and `Stopped::more_sent` counts the rest. After the last lift, a direct foreground query must confirm the expected app. A different app or no answer leaves the unconfirmed taps unknown. When keypad frames are available, a change on an untouched key can stop a row early. Matching pixels cannot authorize another tap. A switch away and back between checks can still go undetected. On devices where the screen tells about Control Center, and on those that hide the app in front, every tap is checked as before.

A batch of 6 taps was measured twice on a real iPhone (2026-12-24, relayed connection, when the limit was still 6).

| Measured | Screen stream open | Closed |
|---|---|---|
| From the first touch to the last lift | 1.16 s | 1.16 s |
| From the request to the capture at the end | 4.6 s | 7.7 s |
| 6 single taps without a batch and without captures | 9.0 s | 11.5 s |

Then the pacing threshold was lowered to 3, and the app was checked while the stream opens. Measured again over the same kind of connection (2026-12-24):

| Measured | Screen stream open | Closed |
|---|---|---|
| From the first touch to the last lift | 1.86 s | 1.90 s |
| From the request to the capture at the end | 5.5 s | 6.7 s |
| 6 single taps without a batch, each until the change was seen | 10.9 s | Not measured |

Single taps went from 9.0 to 10.9 seconds because the check after a tap and the check before the next one waited in line. Now the next tap uses the answer to a question sent after the previous tap, if it is not older than 500 ms. The capture at the end is only taken when `Batch::show` is on. The 500 ms are assumed. After this change, a batch of 6 was measured again over the same kind of connection (2026-12-24, once each).

| From the request to the end | Screen stream open | Closed |
|---|---|---|
| Without a capture | 3.8 s | 4.6 s |
| With the capture | 6.3 s | Not measured |

The batch with the closed stream could not judge whether the screen changed, because a stream that was just opened does not know yet whether the screen is still.

### Checking while the stream opens

If the expected app was seen in front within the last 60 seconds, the app in front is asked for while the tap is being prepared. If more than 1.5 seconds have passed since the question when everything is ready, it is asked again. If the app is wrong, nothing is tapped and the stream is closed. The stream stays open for 30 seconds after the last request (5 before). How much time this saves was not measured on a real iPhone.

## Input events

Each tap gives one object whenever its state changes (`Control::events`). `sent` means that touch and lift were sent, not that the app received them.

`seen` rests on the screen stream that is already open for the tap. According to `display_stream/rtp.rs` and `hevc.rs` in idevice, the iPhone sends HEVC over unencrypted RTP. The motion detector counts the bytes of each frame.

For a single named tap with `--wait seen`, the worker can also compare the app pixels just before contact
and after the screen has settled for 300 ms. In three runs on an iPhone 13 Pro Max with iOS 27, the
separate screenshot hit its one-second deadline and a tap on “모두 지우기” at zero returned `seen`.
The new comparison uses the existing RTP assembler and the Apache-2.0 licensed `rusty_h265` decoder
in memory. It keeps a bounded queue and skips the comparison if decoding falls behind, if the reference
chain breaks or if either frame is at least 150 ms old. The worker samples the latest frame after
permission, when it dispatches the first touch. It compares brightness and color only inside the
display crop of each plane, allowing for compression noise. The thresholds and results have been tested with a pretend iPhone
and still need verification on hardware. Feedback never permits an input.

The default named tap returns at lift. For a portrait Calculator screen the feedback task can still
recognize a flash that restores exactly the original app pixels. It compares process-local fingerprints
below the top strip after 300 ms of stillness. It needs a fresh frame on each side, the same decoder,
the same continuous foreground and no later contact. It neither requests a frame nor captures a picture.
Without that evidence a motion spike can still be reported as `seen`.

On an iPhone 13 Pro Max with iOS 27, a larger non-key frame 127 ms after contact on “모두 지우기”
passed the 71 ms round-trip threshold. There was no decoded picture before contact to compare with
the result. After a fresh scan, the worker can request a missing key frame on the open stream.
Before waiting up to 300 ms, it budgets time for the two remaining scans, all three direction
checks and the tap through lift. Asking for a frame can require a second scan. If the request
expires during the second direction check, the worker needs a third scan to verify the target.
A repeat using a saved button never requests a frame because that would break the video
coverage needed to reuse the button.

In simulation, the worker skips the request under short deadlines. With a 150 ms scan and a
140 ms direction check, it taps at 290 ms and lifts at 340 ms under both the 860 ms and 900 ms
limits. With a 250 ms scan and a 240 ms direction check, it taps at 490 ms and lifts at 540 ms
under both the 1,601 ms and 1,800 ms limits. When there is time for a comparison, the highlight
returning to the original pixels gives `no_change`, while a changed digit gives `seen`.

A request makes the motion detector uncertain until the video settles. If the key frame never
arrives, the first larger non-key frame can still show a change after contact. The request itself
and the end of the uncertain interval cannot establish `seen`. Without a new change or a reliable
comparison, the result stays at `sent`.

Seen on one real iPhone (2026-12-24, Calculator): a still screen also sends about 60 frames per second, of 646 to 657 bytes each. After a tap, frames of more than 1000 bytes came.

| Rule | Value |
|---|---|
| Still screen | 5 frames in a row whose sizes differ by at most 16 bytes |
| Change | On a still screen, a frame that is not a key frame and is larger than 1.5 times the size before plus 16 bytes |
| Waiting time | 1 second (`Limits::change`) |

This rule was chosen from the frame sizes recorded then, and run again on the same recording. All single taps on a still screen were seen as a change after 132 to 212 ms, and taps on an empty place were not. One change that had nothing to do with a tap was seen too, and we do not know why. Later, on the real iPhone, single taps in Calculator and Settings became `seen` 86 to 231 ms after the lift, and there was no wrong `seen` close to 0 ms. In another app with a list, one ended at `sent` and one became `seen` after 308 ms. Whether this fits other devices is not known.

| Case | What is reported |
|---|---|
| A still screen changed after the tap | `seen` |
| A still screen was watched to the end and stayed the same | `no_change` |
| The screen was moving, the change of an earlier tap was still awaited, or there is no stream | Stays at `sent` |
| Motion earlier than the measured round trip (or 100 ms after contact if unmeasured) | Cannot prove `seen`. Keep watching for later motion even without a reference frame. If only the early flash occurred, matching settled pixels in the same app can still prove `no_change` for a named tap. |

The clock starts when the first touch goes out, after permission. In the paused-clock Calculator tests, a 40 ms permission check followed by a flash 75 ms after contact still leaves the flash inside the 100 ms window. A second change 350 ms after contact can establish `seen` even if the reference frame was missing.

Taps in a batch are only reported up to `sent`, because in a quick row nobody can tell which tap changed the screen. The whole batch is reported with one `input.batch`. A clock or a moving picture can look like a change too, so `seen` does not prove that the tap caused it.

## Swipes and single keys

**None of this was confirmed on a real iPhone.**

- A swipe is sent in parts between two points, one every 16 ms.
- Return, delete, tab and the arrow keys are sent with the same virtual keyboard as text. Attaching and removing it takes a few seconds each time.
- Home, lock and volume are sent with `IndigoHidClient::send_button` of idevice. They use the usage numbers of the USB HID consumer page (lock 0x30, home 0x40, volume 0xE9 and 0xEA). `native.rs` in this repository already used the one for lock. The others are known to us as standard numbers and have to be checked on a real iPhone.
- Home and lock are sent from any app, but not while the iPhone is locked, so that they do not wake it. After an input that ended as unknown, one has to look at the screen first, as with any other input.

## How often the app in front is checked

### When the iPhone tells it

Reading a screen or preparing an input opens one connection that listens to what the iPhone sends when the app changes. If it says during an input that another app came to the front, the input stops right there. The name of the service, the order of connecting, `deviceSetAppMonitoringEnabled:`, `hostAppStateChanged:` and `deviceApiVersion` come from sections 3, 5 and 6 of the [reading protocol](screen-reading-protocol.md).

- The news only tells what changed. What is in front at the beginning comes from the process list.
- A `state` of 8 counts as being in front. This value was seen on two iPhones. On the first one, in 25 moves between apps, the screen settled 20 times. All 20 times the process list said the same, and the news always came first.
- Every 0.25 seconds it asks for `deviceApiVersion` to see whether the connection is alive. The answer says only that, and does not prove that the app is still the same, because news can come late. News does not tell about locking, so that is asked at the same time.
- If the last such check is older than 1 second, the input stops and asks again. Without an answer for 3 seconds, listening ends and the way of asking below is used. The same goes for an iPhone without this service.
- Idle pings and delivery checks after finger lift can use a sign of life and lock check together. An answer confirms that the connection works. The monitor can still miss a switch, even between apps with identical display names. A late beat, lost listener, lock, app transition or an ambiguous answer invalidates the cached screen.
- The listener gets an initial process list after enabling notifications. It needs another baseline after reconnecting, a heartbeat gap, a possible user touch, an app transition or unlocking. It waits for a transition to settle and can use a recent direct answer from that interval. A list that takes over five seconds ends monitoring. A quiet listener does no periodic process listing.
- If it is not clear what is in front, for example two apps at once, the input does not stop but asks again with the process list.
- Releasing the connection or giving control back to the owner also stops the listener used for text-only readings.

While text was going in, the iPhone was sent to the Home Screen, and the keys that still went out after that were counted. Measured 6 times each, it was 10 to 61 keys without the news (28 on average) and 6 to 26 with it (13 on average). The 61 without the news are probably because the list of the iPhone showed the new app late.

### When it has to ask

The `app in front` measurement includes the DTX `runningProcesses` reply and a concurrent lock check.
The phone sends the process list and the host filters it. There is no fixed one-second delay in this call.
The listener can adopt an independent list before the normal two-second settling interval only when a
positive foreground notification, a later process request and a subsequent lock heartbeat agree.
The request must follow the start of monitoring and the last transition. A departure, possible touch,
lock or gap cancels this opportunity. All event counters still apply to the operation in progress.

How late the news comes was measured 20 times each on an iPhone 13 Pro Max (iOS 27.2.1), from the moment the command was sent.

| Change | First news | Last news |
| --- | --- | --- |
| From an app to another app | 0.26 to 0.41 s | 1.05 to 1.14 s |
| From the Home Screen to an app | 0.18 to 0.35 s | The same |
| From an app to the Home Screen | 0.47 to 0.72 s, and 1.66 s once right after connecting | 1.15 to 1.2 s, and 2.38 s once right after connecting |
| From the app switcher to the Home Screen | 0.46 to 0.73 s | 2.6 to 2.82 s |

So it decides like this:

- News that another app came is believed at once, and the input stops. No news only proves something about the time up to 2 seconds ago, and up to 1 second ago while typing letters. For 5 seconds after the first news of a connection was used, it is 2 seconds for letters too. News that is later than this is not caught.
- From the first news until there was no more for 1.5 seconds, the app counts as changing. Within one change, up to 0.8 seconds passed between two pieces of news. What comes during that time is not used as proof, and the iPhone is asked.
- Ordinary foreground requests, quick text reads and single named taps trust a live, settled listener by default. Its foreground must agree with a reconciled process list. An app or lock event invalidates that baseline immediately. A new accessibility root prompts a direct check even if the monitor is quiet. Text entry, explicit screen comparisons and identifier reads keep their direct checks.
- This trades detection of silent switches for lower latency. A delayed or lost notification can let a command expose text from a protected app or touch another app. A heartbeat cannot rule this out. The screen cache has no time limit while the listener stays active and unchanged. Use Face ID for sensitive apps and Tailscale access controls for the controlling computer. The app filter alone cannot enforce that boundary.
- During [quick taps](#quick-taps-in-a-row), a foreground answer or listener news can pace the next tap. A monitored row can use the next heartbeat without querying the app directly.

Even short text entry can stop if the app changes or its history is lost. Before the first app list arrives, an unrelated process leaving the foreground or a system window appearing can stop typing even if the intended app stays open. Check the app and read the field again. Enter only what is missing. Notifications may arrive late or never arrive. A separate Return has its own checks.

With Rust `Type::submit` or `Step::Type` and `Field::Read`, the field can match even when Return is held back. A slow app check or a gap in app history can stop submission even if the same app is visible. Check `Typed::returned` and read the app and field again before retrying. If the result is missing, Return may already have gone through. Enter only missing text and check whether the app accepted it before submitting again.

While typing, at most 30 keys are sent after the last moment at which the right app was proven to be in front. After that it waits with no key pressed. While news can be expected within 1 second, it asks only once every 3 seconds. Otherwise the app in front is asked for every 0.1 seconds too. An answer that took more than 3 seconds does not count, and after two of them in a row the input stops.

The first usable news can come after typing starts. The five seconds of warm-up start when the worker sees a live, settled report for the expected app, even in the middle of typing. A different listener starts over. Stale, missing or unclear news still requires direct checks.

These are medians of times measured on the same iPhone, taking turns between the two ways, in Calculator and Notes. Each text went in over a new connection, and the load of the Mac was 13 to 24. Only in two of the three runs with mixed text and without the news was it 27 and 31. The mixed text has 221 characters in Korean, English and signs, and changes the keyboard 8 times.

| Task | Times measured | Without the news | With the news |
| --- | --- | --- | --- |
| One tap (until `seen`) | 48 each | 1.2 s | 1.2 s |
| A batch of 9 taps | 6 each | 7.1 s | 6.8 s |
| 2 Korean characters | 5 each | 5.6 s | 5.8 s |
| 23 Korean characters | 5 each | 8.1 s | 8.4 s |
| Mixed text of 221 characters | 3 each | 35.9 s (34.5 to 47.5) | 32.7 s (30.1 to 32.7) |

With the mixed text, 4 to 5 seconds went into waiting for the check of the app. Almost all of the rest is keys and changes of the keyboard. A short text comes right after connecting, when the news does not prove anything yet, so it asks just as often as without the news.

The iPhone answers only one question about the app in front at a time. So the next question waits until the one before has ended, and the age of an answer counts from when its question really went out.

No more than 8 keys that the iPhone has not written yet are sent ahead. The iPhone takes 18 to 36 ms per key, so by calculation the letters that still appear after a stop are done within 0.3 seconds. This was not measured on a real iPhone.

**On a real iPhone, one check took 1.5 to 2.0 seconds** (measured 3 times, 2026-12-24, Wi-Fi). Two questions that were sent one after the other are now sent together, and small packets no longer wait until the one before has arrived (`TCP_NODELAY`). The time after this change was not measured.

### Double taps

The second tap has to go out within 250 ms after the first, but over a relayed connection the answer about the app in front takes 0.6 to 0.8 seconds. So when the answer is late, the screen stream is used. On a still screen this adds no waiting time.

| Case | What it does |
|---|---|
| The answer that the app is right comes within 250 ms | Sends the second tap |
| No answer, but a still screen stayed the same for 250 ms after the first tap | Sends the second tap |
| No answer, and the screen changed or the stream broke | Does not send the second tap and ends as unknown |
| The last answer took longer than 250 ms and the screen is moving | Waits 2 seconds for it to stop, and if it does not, sends not even the first tap |

250 ms was chosen because on a real iPhone a change was visible at the latest 212 ms after the touch. Whether iOS takes this interval as a double tap was not confirmed on a real iPhone. In Calculator over a relayed connection, the first tap changed the screen, so the second was not sent. Things that react at once to a tap cannot be double-tapped over such a connection. The second tap can still go out when an app starts to change later than 250 ms, or when the iPhone locks and the frames just end without a change.

## What an earlier input leaves behind

- One capture is good for one input request only. Once anything goes out, captures from before are over. A batch counts as one request. Before, a capture could be used several times within 60 seconds.
- If a lift is not confirmed, the lift is sent first on a new connection, or when the iPhone answers again, after opening the screen stream. No other input is sent before that.
- If the caller is gone before it reads the answer, that input counts as unknown, and the next input is only sent after the screen was looked at again.
- If the `parent` of a screen element does not come before it, the whole reading is thrown away.

## When only apps get no answer

On one iPhone (iOS 27.2.1), listing and opening apps stopped getting answers, also over new connections, while the app in front, captures and input still worked. It began after two connections had been open for a moment and one of them was closed while it read the list of apps. Whether that was the cause is not known. Restarting the iPhone fixed it, once. ([#94](https://github.com/oobg/orchardhand/issues/94))

- The list is read with `AppServiceClient::stream_apps` of idevice (`core_device/app_service.rs`), up to its end. On an iPhone 13 (iOS 27.2.1), `list_apps` with the same options got no answer in 30 seconds, and the stream gave 83 apps in 0.3 seconds.
- When an open gets no answer within `Limits::open`, the module asks once what is in front. If that is answered and the iPhone is not locked, the reason is `AppsSilent`. For a list it is `AppsUnlisted`, and opening by bundle ID is still tried. An app that came to the front after all does not count.
- `Control::are_apps_silent` remembers it until anything about apps is answered, or until there is a new connection.
- A list of apps is not cut off when its caller leaves, the time runs out, or the owner stops everything. It goes on in the background, and the next request joins it. Nobody waits for it when stopping or taking control.
- `Control::close` cancels it once it has taken 2 seconds in all, before the connection is closed. A new connection in place of a silent one also begins only after it was cancelled.
- After 3 minutes without an end, or when an app was opened meanwhile and it has taken longer than `Limits::open`, the next request cancels it and begins again.

Apart from the stream, all of this was only tested with a pretend iPhone. A process that is killed closes its connection without waiting.

## Moving between apps

Seen on one real iPhone (2026-12-24).

| What was done | Result |
|---|---|
| Pressed the Home button (consumer page 0x40) for 200 ms | Goes to the Home Screen |
| Pressed it twice for 80 ms, 120 ms apart | The app switcher opens. The value for the app in front stays the same |
| Pressed the Home button once in the app switcher | Goes back to the app from before. So it is pressed once more if the Home Screen is not there within 1.2 seconds |
| Pressed the Home button for 1.5 seconds | Goes to the Home Screen. Siri does not start |
| Swiped sideways along the bottom edge (twice, at different places and speeds) | The app does not change |

Because swiping along the edge does not work, going back opens the last app that this connection saw in front before. It does not tap the screen, so it cannot press the wrong thing whatever covers it. An app that a person opened is not known if nobody asked in the meantime. The second press of Home and this way back were not run on a real iPhone.

Home, back, the app switcher and opening an app also work after an earlier input ended as unknown, because they do the same whatever is in front. Quitting and reopening an app is left out, because the app can lose its contents. Reaching the Home Screen alone does not count as proof that Control Center is closed.

The value for the app in front stays the same while the app switcher is open. So in a batch, only opening an app, Home or back may follow the app switcher, and captures from before cannot be used. If there are apps to keep out, no picture of the app switcher is given out, because the card of such an app could be on it. The app switcher counts as open until the iPhone goes to the Home Screen or another app comes to the front. If the app from which it was opened is opened again, it only counts as closed once the screen was seen to change.

Between two presses that mean Home there are 0.6 seconds. If they come faster, iOS takes them for a double press and opens the app switcher. This was seen with 0.12 seconds in between. The 0.6 seconds are a guess.

With touches prepared, the keyboard on the screen stayed visible.

## Pictures while some apps are kept out

The answer about the app in front only covers the moments before and after a picture. So if there are apps to keep out (`keep_out`), a picture is only given out if the screen stream did not move once from the first question until the answer after the picture, and for at least 300 ms after the picture. It waits up to 1 second for a moving screen to stop, and refuses after three tries. It also refuses if there is no stream or if it breaks in between.

A picture of a moving screen is given out too while the iPhone tells about changes of the app. This needs a connection that was alive, and no news, from 2 seconds before the picture until 2 seconds after it. A picture that is out cannot be taken back, so this is twice as long as elsewhere.

Limits that remain:

- The stream only shows the size of the frames. A small change, or one that falls together with a key frame, can be missed.
- `Control::capture` takes no apps to keep out. A picture taken separately before an input does not have this check, so the caller has to check the app in front.
- The 300 ms and the 1 second were not chosen from tests on a real iPhone.
- If the owner opens the app switcher by hand, no news comes. Cards of other apps can be on the picture then.
- A picture probably also goes out when picture in picture of an app to keep out moves on top of another app. This was not checked on a real iPhone.

If only the process that draws web pages is in front and no app, the answer is unknown and not the Home Screen.

## Reading the screen as text

Made from the [reading protocol](screen-reading-protocol.md) and the [format](screen-tree-format.md) only. The connection is opened with the public API of idevice. DTX messages and the archive format (NSKeyedArchiver) are read by our own code, following the protocol.

- Only one reading runs at a time on one iPhone. If the caller stops waiting, the message to end the reading is still sent. An unconfirmed stop ends the operation with a warning or error. The reader closes the service socket before another request can start on a fresh socket.
- It waits at most 8 seconds for data. For identifiers it normally waits 3 seconds from the request. A slow first screen gets up to 2 more seconds from its arrival, within those 8 seconds.
- With protected apps (`keep_out`), the worker checks the app before and after reading. An observed departure and return invalidate a reading even when the same app is back. A transition the phone never reports can still be missed.
- The value of a password field (trait bit 24) and of elements of an unknown type is hidden. Bit 24 was only confirmed on web pages.
- Calculator, Settings and Safari were read on an iPhone 13 Pro Max (iOS 27.2.1). It took 1.0 to 1.5 seconds until the identifiers were there, and the end was confirmed every time.

In a later iOS 27 run over Tailscale, 5 of 20 commands reported an unconfirmed stop. The timing line alone cannot
identify the transport error. A [simulated TCP peer](../../src/control/iphone/tree/transport.rs) sent a partial
stop reply followed by FIN on 5 of 20 readings over one tunnel. With the same adapter as the phone connection,
all five used to fail. All 20 now complete. Separate simulations still reject a reset during a reply, a lost
tunnel and a silent service. These are simulated results pending a repeat on the phone.

### How often it asks the phone

A direct `app in front` check asks for the running processes and the lock state in parallel. The process service sends the whole list. Ordinary checks validate the whole reply but copy only foreground entries. Other questions on the same connection can queue behind a list. There is no fixed one-second pause.

Typing into a focused field checks its identifiers and keyboard, checks the cursor again while connecting the keyboard and reads back the result. A single monitored keystroke keeps the direct app check before the key and the delivery check afterward. It skips a speculative process list while pressing and releasing the key. When a keyboard switch probe types the entire request and confirms the exact addition, that reading also serves as the final comparison.

In the simulation for [#215](https://github.com/oobg/orchardhand/issues/215), the address bar moves from (214, 868) to (170, 574) and narrows when the keyboard appears. The batch uses four accessibility readings to locate the bar, check focus and the keyboard, check again while connecting the keyboard and compare the text. A named tap still checks the app after lift. It skips the separate screen request between the tap and the focus check.

On an iPhone 13 Pro Max with iOS 27, Safari reported the address field as `TabBarItemTitle` at (155, 858, 119 × 20) before a tap and as `URL` at (20, 550, 300 × 48) with focus afterward. Both readings called it `주소` and withheld its value. A simulation checks this change when the caller explicitly names `주소` or `Address`. A tap by type alone cannot authorize it.

The native address bar must be the only input field from the tap through the last key. The worker checks this when the keyboard appears, when connecting it or checking its layout, when reading back the text and before a follow-up key. A web field with the same name and identifier stops the batch even if the cursor disappears for that reading.

A foreground query started while connecting the keyboard can miss an app switch during the field read. The worker asks the phone directly again before the first key, even if the listener still reports Safari.

With a reconciled listener, the named tap can use one full scan even without video. The scan still ends with a direct foreground check. Before typing, the worker asks directly again after lift because a heartbeat can still reflect the screen before the tap. The listener tracks touches and app changes from before contact through typing. If the arming answer expires during a scan, the worker asks directly before checking orientation. This can catch a switch to a protected app even if Safari returns during the orientation check. The worker still checks for later switches just before key down.

The simulation in `safari_monitored_tap_and_type` uses a paused clock, a 1.1 second foreground query and a 2.3 second AX scan. The new times include the direct foreground query after lift.

| Named tap on `주소` followed by | Foreground queries, before → after | AX scans, before → after | Simulated seconds, before → after |
| --- | --- | --- | --- |
| `example.com` | 8 → 5 | 5 → 4 | 20.77 → 15.17 |
| `안녕Hello` | 11 → 8 | 7 → 6 | 30.275 → 24.675 |

If a full scan omits every identifier after the field has been identified, the worker can request one more full scan. Both scans must show the same app root and a single focused, nonsecure field with the same name, kind, web status and exact frame. Only the retry with the original identifier can confirm the field. A conflicting identifier, a second omission or a password field stops input.

When connecting the keyboard requires this retry, the worker checks the listener history for touches and app changes and asks the phone directly which app is in front. It repeats both checks before the first key, even when the caller has no protected apps.

On an iPhone 13 Pro Max with iOS 27, four named address taps succeeded and all four texts stopped before the first key. In the mixed run the last foreground query ended at 12,594 ms and release began at 13,095 ms. The 500 ms keyboard rest also runs when the first key is refused. The call timings do not identify which listener notification arrived.

In a later run the first focus scan took 4,445 ms and release followed immediately. The worker now checks for an interruption before starting the next scan. A simulation with Safari and a lowercased InputUI bundle ID in the full list reproduced both stopping points. The phone's timings alone cannot identify that process. Full lists and notifications now recognize the same system bundle IDs regardless of case. An unrelated bundle with the same executable name still blocks typing. Timing notes report only the kind of interruption, without app names, field contents or process details.

The paused-clock test `safari_keeps_the_address_through_keyboard_preparation` uses the measured delays and simulates a temporarily ambiguous cached view during the 1,181 ms keyboard connection. A full process list can reveal another app even when no individual notification arrived. An unclear full list, a possible touch, a lock, an app departure, a different app arrival or a listener gap stops typing even if the next list shows Safari alone.

The scan requested alongside the keyboard can finish before it connects. After a change to the cached foreground or an InputUI transition during that scan, only a full scan requested after the change can confirm the same nonsecure field and identifier. An InputUI notification changes the layout without resetting the app history. This shares the single retry for missing identifiers. The listener must again report the expected app, and the phone must answer directly before the key. A focus or layout notification during the confirming scan or before the first key invalidates it, including a notification during the final permission check.

On an iPhone 13 Pro Max with iOS 27, the keyboard opened and `com.apple.StickerKit.StickerPickerService`
left the foreground 723 ms after lift. A direct query still showed Safari. The listener treats this
bundle ID like InputUI, including a departure with no earlier arrival. A simulated replay checks
English and mixed Korean and English typing, and verifies that a real interruption still stops the first key.

`value=withheld` describes what the caller sees. The worker compares the original value privately, including when typing replaces the selected address. It asks for identifiers and the starting value before typing. If the phone omits that value, an existing prefix could hide lost letters. A single run of keys can still go out with an unconfirmed result. That result cannot authorize a keyboard switch, a deletion or a follow-up key.

The final reading always requests identifiers. Even when the starting field had no identifier and the text matches exactly, a new identifier can reveal a different field or a password field. If the phone omits the final value for a field without an identifier, the worker retries once and checks the identifiers again.

A keyboard switch can move the cursor. When the field has no identifier and the switch sent only part of the text, the worker checks that the same field still holds that prefix before continuing. Each subsequent batch key needs a complete reading with a readable value. On phones that supply the screen directly, the worker checks focus again after the keyboard appears. A protected app name stops input even on an otherwise empty screen.

Without video, a quick read with protected apps needs only one complete scan when a reconciled listener covers it from start to finish with the same foreground and layout. A changed accessibility root still triggers a direct check. Without this evidence the worker compares readings and keeps what they have in common. Without a listener, between consecutive scans of one screen request, the direct answer that ended one can also start the next. It must have just arrived, within 100 ms, and still meet the age limit for starting a reading. A fresh question still follows each scan.

For the very next ordinary quick read without a stream or listener, the first comparison can be with the complete screen just delivered to the same reader. Only a keyed hash of the visible screen, app, reader and protection rules is kept for this comparison. It expires after 10 seconds. The phone still supplies a new tree between two app checks. A difference, a warning or an intervening request rules out this shortcut. Inputs never use it.

The following times use a paused clock and the fake phone in `tests/control.rs`. Each app check took 1 second. Each screen scan took 1.7 seconds. Typing 70 Korean characters used 2.4 seconds of preparation, a 3.07 second first scan, two 1.55 second scans and first news after 9.3 seconds. Times overlap.

| Request | App checks before / after | Scans before / after | Seconds before / after |
| --- | ---: | ---: | ---: |
| First protected screen | 4 / 3 | 2 / 2 | 7.4 / 6.4 |
| Same screen again | 4 / 2 | 2 / 1 | 7.4 / 3.7 |
| Typing with late news | 12 / 9 | 3 / 3 | 19.91 / 18.11 |

### Repeated requests on a monitored connection

A first quick screen starts the listener before requesting the foreground. A closing process list can
establish the first baseline on the next beat, within 300 ms. The listener must have been active before
the dump and its generation must still match. The first transition from uninitialized video to still
video can also qualify when it precedes the dump and there has been no motion.

After a complete Calculator result, the reader can keep a separately redacted quick map built without
identifiers. It compares the public labels and kinds, requires the same reader and policy, and waits for
acknowledgement of the full result. Clear can consume this map once. A tap on C cannot establish
All Clear. For an explicit AC tapped with `--wait seen`, a changed display can supply a second
one-use AC candidate. It requires a new stationary picture after lift on the same stream, the
original listener generation and identical keypad pixels. The comparison covers the full width
from the highest button or key through at least 95% of the display height. This includes
keys above AC and extends through the lowest control, including partial chroma rows.
Missing control bounds require the entire picture. Only the comparison with the pre-tap keypad can exclude a Home indicator redraw
below the controls. The second selection repeats the bounds, direction and post-permission
foreground checks and cannot renew itself.

When a Calculator row has to read its keys, a cold decoder can request its first key frame
on the existing stream during that scan. For a single named Calculator tap that needs feedback,
the worker makes this request before the scan. The motion detector marks a key request uncertain.
Waiting for that uncertainty to settle first avoids invalidating the scan and repeating the
direction check. An actual change, an ambiguous key or a stream that stays uncertain can still
require a comparison. No key request bypasses the quiet period after an earlier input.

Except for the stationary All Clear check below, the first contact on a delivered Calculator map requires a still frame
that started arriving after the worker selected the button or the entire row. This applies to named
taps, batch steps, fixed sequences and presets. The picture at selection must already be
current. The worker gives the existing decoder one 60 ms interval from selection to show
exactly matching app pixels. The interval never restarts. A frame that starts at 65 ms
can still show Calculator after a switch at 70 ms when decoding ends at 95 ms and
the notification is 140 ms late. The same risk applies to every later interval.
The tap decoder carries the earliest RTP packet time through reassembly and decoding.
Viewer timestamps still refer to the last packet. The new frame must remain under 150 ms
old and the listener must still report Calculator through permission and finger down.
Without fresh evidence, the worker checks the foreground directly and requires a matching
new accessibility scan before selecting again. A changed layout stops the request.
Subsequent contacts in a fixed row retain the existing event checks. The direction check normally uses
the same SpringBoard service connection and asks for a fresh answer. The connection is discarded on reset.
The worker needs explicit All Clear evidence from the monitored keypad. A silent half turn can leave the listener counters
and video dimensions untouched. The worker verifies the interface direction after permission, using
a live device report or a fresh SpringBoard request. A disagreement stops the tap.

The worker keeps one complete quick screen in memory for text delivery on the same uninterrupted listener. It must have reached the same reader under the same protection rules. Fields, keyboard keys outside the verified Calculator pad and warnings rule out reuse. A `withheld` marker can stay only when the corresponding text is absent. The worker checks for copies of withheld values in the app name, bundle ID and other elements before it discards those values. If a copy remains, the worker skips the cache. The worker removes device handles and private slider values. A new delivery gets a fresh screen ID and retains its capture time. A lock, app or accessibility event, handover, listener gap or changed video invalidates the screen. The worker treats `hostInspectorMonitoredEventTypeChanged:` as a possible touch and requires a new baseline. The [observations](screen-reading-protocol.md) do not distinguish automation from the user or guarantee an event for every touch. A monitor can miss changes, particularly without video.

Home has no app bundle ID. A blank accessibility name qualifies only when the foreground says Home and there are no app cards. If the read starts monitoring, the first heartbeat must precede the data and the listener must report no intervening changes. The next request can wait up to 300 ms for the listener to adopt the closing list. A live, reconciled view is required before delivery. This cannot tell Home from every system overlay.

The iOS 27 Home Screen run spent about 3.5 seconds reading elements each time. In the simulation with withheld names and values, each scan took 1,750 ms. The first monitored read took one scan with or without protected apps. The next two requests made no scans or direct foreground calls, even with direct calls set to take 1,911 and 2,311 ms.

A single named tap can keep a separate, handle-free button selection. It requires the same reader, rules, monitor, app and layout. When video is present it must be live and unchanged. Without video, the worker can use one complete scan if the input service was prepared first and a reconciled listener covered the scan. Otherwise it needs two matching scans. A repeat can use the existing evidence immediately, before any new frame or delayed notification arrives. The selector and overlap checks run again. A different choice, stale video or movement requires a fresh scan. Fields and choices that need two readings cannot use this path. The worker checks orientation, permission and the view again before finger down. Delivery can use the next background heartbeat.

The top-edge boundary of 0.08 excludes fast taps and raw point taps from the top strip, even without a listener. This guard checks the final point locally. It does not infer a banner from an app button's label. Explicit screen comparisons still allow normal navigation buttons after fresh overlap checks. The overlap policy and the owner's excluded zones apply everywhere. A banner below the strip can still go undetected.

These paused-clock measurements use the fake phone in `tests/control.rs`. Each full foreground and lock check takes 1,000 ms and each complete tree takes 150 ms with a prompt stop reply. A late reply adds its actual delay up to the two-second deadline. Zero means no simulated phone wait. These figures exclude CLI startup, transport and host processing.

| Request after connecting | Time | Full process lists |
| --- | ---: | ---: |
| Protected screen without video, one new scan | 150 ms | 0 |
| Same protected screen from memory | 0 ms | 0 |
| Repeat button tap through `sent`, including foreground preflight | 50 ms | 0 |
| Single key with an attached keyboard and a settled screen | 2,035 ms | 2 |
| Three Korean characters with field verification | 3,300 ms | 3 |

The paired comparison starts 350 ms after the previous lift. Additional repeats at 0, 25 and 12,000 ms each took 50 ms with and without video. The key follows three seconds of still video. These intervals, initial synchronization, connecting a keyboard and waiting for visible tap results are outside the measurements. The typing test includes three field reads. Run `cargo test --locked --test control -- --nocapture monitor` to repeat the measurements.

### Opening an app and tapping its buttons

`ohand taps` sends a distinct one-screen request with an optional open and one name per argument.
An ordinary `ohand run` can still select each button on a different screen.
A launch starts the foreground listener while confirmation is pending. The launch answer can describe an app
that has already left by the time the phone is ready. Without a reconciled live view or a verified
arrival from a reconciled origin, the worker asks for the foreground again immediately before AX. Each scan also needs a fresh closing check unless an uninterrupted,
reconciled listener covers the dump. A first process list that arrives during a dump can qualify only if
a heartbeat preceded the data, there was no earlier publication or gap, the generation stayed unchanged
and the same app is in front.

When a reconciled listener covers the launch origin, the worker gives a foreground notification
up to 500 ms after the launch reply to arrive. The first keypad scan waits at least 300 ms from
that reply, including time spent preparing input. After that interval a positive arrival can
start the scan even while the listener reports motion. It must account for the entire
transition and match the live publication. Without that evidence the worker
still waits for the burst to settle while heartbeats stay fresh, within the five-second limit.
A pending process list cannot authorize a tap. Without a reconciled view or a trusted root
the managed reader still checks the app independently after the scan. An unmanaged
row starting from a watched origin can finish reconciling during the scan and checks the entire
history again before exposing the tree. It asks independently after permission, before its first down.
A launch discards ordinary selections. A matching name or layout alone cannot rule out a different mode,
an overlay or an unreported switch.

For the [learned Calculator keypad](../reference/learned-times.md#fixed-keypad), only a monitored
return through Home and a positive Calculator arrival from that reconciled origin can qualify.
A direct Home answer can beat the first listener publication. With a saved layout the worker
allows up to 300 ms before launch for the same listener to reconcile Home. This wait counts
toward the five-second limit shared by launch confirmation and keypad reconciliation.
The minimum animation hold still starts at the actual launch reply. After the animation
it allows up to 500 ms within the launch deadline for the monitored app and keypad picture
before looking up the layout or starting the first scan. When the arrival
invalidates its process list, the worker asks for the replacement during the launch animation.
Only the listener can reconcile it on a later lock heartbeat. A failed launch that stays on Home
before selecting keys discards the session candidate. If the saved pad lacked an independent
bounds feed, the worker removes its coordinates and keeps only the width, height and orientation.
The next launch must read the keypad through AX before contact. A size or orientation mismatch
stops the row. A pad learned with independent bounds still requires that report for reuse.
An idle refresh without video coverage drops the live screen. A conflicting keypad, protected app
or lock still invalidates the file. A matching app version, file and
portrait picture are also required. On the first launch after reconnecting, the worker checks a
checksum of the private layout, build, encoded dimensions, visible crop and keypad. The worker
hashes the visible planes from the top edge of the first fixed key down. The number above the
keys is excluded. Only the combined SHA-256 digest is saved, without pixels or a separate image
fingerprint. A different keypad forces a fresh AX scan. Integrity depends on the owner-only
file permissions. The current decoder generation and app pixels below the excluded strip must
match across selection and permission. Later launches on that connection also compare against
the in-memory frame. A launch animation that outlasts the minimum hold gets up to one more
second to settle before the worker pins the first AX layout.

During the first AX scan and the subsequent permission check, a fragmented HEVC picture
can temporarily hide the decoder. A marker can also reach the packet reader while the decoder
still shows the previous picture. If the original 150 ms wait ends with that picture still stale,
or assembly hides it, the worker can finish one access unit already in flight. This requires a
confirmed sender clock, an established RTCP byte counting convention and no packet gap.
Between sender reports, both packet and byte counts must match the distinct RTP packets
received. A mismatch in either direction immediately invalidates the picture and the pending
wait, even if the decoder already published the picture. The first packet fixes the deadline
at 150 ms from receipt, within the batch deadline. A later unit cannot renew it.
The worker requires the exact marked time, decoder generation, app pixels, scene and
monitored view. A wait during permission also requires fresh direction and foreground replies
before contact. This path never requests a key frame or retries a tap.

When ReplayKit stops sending RTP on a still screen, HEVC can hold one last picture
even with an empty input queue. Between packets the worker advances a separate decoder
from the last key frame. Its compressed data and index share an 8 MiB limit, independent
of the 320-picture input queue. After 100 ms of silence it drains only that decoder.
Only the actual final picture in display order can match the last marker. The live
decoder keeps its references for the next redraw.

For launch, result delivery and All Clear, retaining an iPhone picture at 150 ms or
older requires a matching sender report covering that marker. The same sender must
advance NTP and match both counts under an established byte convention. A count
mismatch or media timeout preserves the highest NTP time seen for that sender.
The sender report must fit its own declared length, including report blocks and
padding. Each following RTCP packet has its own boundary. Reports with unchanged
counts can maintain this evidence for a still display. A new packet revokes
coverage, and five seconds without fresh confirmation expires it. The ten-second limit
still starts at the first packet of the picture. Neither a report nor a completed
decode changes that time or supersedes an input, listener event or changed scene.

On iPhone, these checks bind the learned points to the same display without querying AX for the
logical bounds. This assumes the point scale stays fixed at the same video size and direction.
A device offering separate live bounds must still report the learned size in points. Losing that
feed forces a fresh scan. A conflicting height with identical video or a moving foreground stops
the row even if a fresh reading finds the requested keys.

For a learned row or an active stream showing All Clear, a matching frame must start arriving after permission
within the original 60 ms selection window. Renewing permission cannot extend that deadline. Without
a local display report, the worker also requests the current interface orientation and waits for a
lock heartbeat requested after permission. The worker compares the live listener epoch against
the pre-permission epoch as soon as permission returns and again at dispatch. A matching current
frame is still required. The direction check catches a silent half turn even when pixels match.

If no new decoded frame arrives in 60 ms, only a standalone All Clear from a delivered result
can use the stationary path. The last frame must match, the scene and listener must remain
unchanged, and the worker needs a caught-up decoder or uninterrupted dated video through
permission. A new packet can temporarily remove the completion mark from a previously
confirmed picture. While the exact picture, receipt time and stream still match, the worker
can wait within the original 450 ms selection window. Dispatch still requires a complete
picture or dated coverage, a new orientation check and a post-permission lock heartbeat.
A decoder or stream loss invalidates this check. Active video keeps its 60 ms deadline.

All Clear remembers whether a separate bounds report was available when the result was delivered.
If that report disappears before selection, a fresh AX comparison must confirm the same public map
and size in points. A loss during permission stops the tap. An iPhone that never provided this
report continues to use the monitored path.

The fast path trusts events already received. A heartbeat confirms the lock state and republishes
the last known foreground. It does not fetch a new process list. If both the app notification and
the video lag by 250 ms, a tap can reach the new app, including a protected app, before either
stream reveals the switch. The frame time measures packet arrival at the host, not capture on the phone.

A verified full result can update the in-memory frame only if all learned keys still agree.
If the result contradicts the learned pad, the worker discards the layout and refuses the next
quick Calculator tap. This also covers a replacement key that prevents caching the result.
An isolated display identifier never supplies a reusable screen. A separate one-use All Clear
candidate requires the explicit AC label from a complete monitored keypad, matching keypad
pixels, and delivery to the same reader. No C location or old display text qualifies.
If a bounds report disappears, compare the same public keys and screen size against fresh AX.
An isolated result also needs a post-permission bundle check. Without independent local bounds,
the worker asks for the foreground in parallel with orientation. Matching pixels and a lock
heartbeat alone can miss an unannounced switch to another bundle with the same name.
A learned row with `--read` starts a quick handle scan after the first contact and joins it
before returning the row. Its app root, orientation, layout, fixed keys and listener must agree.
The scan may end during a highlight. The worker holds the verified launch picture only until
the scan identifies the AC region, then compares its fingerprint with the settled result.
No handle is ever written to disk or used on a later launch. An app change, lock, local touch, layout event or
gap invalidates the evidence. A failed dispatch never triggers automatic replay.

The paused-clock tests in `fake::layout` simulate a 250 ms launch and a 1,597 ms AX request.
With a separate display report, the first contact takes 2,187 ms with one keypad scan, then
590 ms with none. All Clear takes 100 ms with no foreground, AX or orientation request.
`native_signals_reopen_and_clear_without_an_ax_scan` disables the separate report throughout,
requires a new process list and heartbeat after launch and charges 200 ms for the foreground
question and 120 ms for orientation. Reopening takes 710 ms to first contact. All Clear takes
220 ms after delivery of the full result, including one orientation check. Neither operation
requests another AX tree. These are simulated times. Device and network latency can vary.

Whether starting at Home or in an app, the worker watches for interruptions from immediately before launch.
The monitor may still be reporting the requested app's arrival while the first scan runs.
The listener can start after the worker has checked the starting screen. Its first reports can still name
that same Home Screen (SpringBoard) or permitted app before naming the requested app. The worker checks
the order of both against the pre-launch observation, including the first publication even though it does
not invalidate a snapshot. If the launch answer precedes the notification and the listener still names
the permitted starting app, the worker waits up to the settling limit before the first scan, keeping
the same channel and history. Once the target settles, every subsequent foreground must name it.
A return to the starting screen after reconciliation stops the row. A heartbeat repeating a
cached screen supplies no new foreground evidence.
A direct answer naming Home before the first publication still counts in the launch history.
It stops a launch from another app, even if the only notification so far was that app leaving.
The answer alone cannot establish a monitor baseline.
A process notification can also name an app that is not in front. The listener keeps its identity
without publishing it as an arrival. The starting screen's departure can arrive late, even during
the first scan. The requested app may report a background state before it first comes to the front.
A departure after arrival stops the row, with one launch exception. Before the first
reconciliation, removing Calculator from a cached process list can expose the original
Home screen. A direct Home answer can then authorize waiting within the original launch
deadline. The worker still needs a new Calculator arrival. A Home notification, a departure
after reconciliation or a different intervening process vetoes this exception.
SpringBoard has the same identity in a list and a notification, even if only its
name or bundle ID is present. The system UI and widget processes excluded from the foreground
list can still invalidate the layout. The launch check fails if its bounded history is incomplete.
A touch, lock, gap, unknown departure, different app or return to the starting screen still stops the row.
The worker checks again after orientation so the listener can finish adopting the closing list.
Layout notices received while asking the opening question precede the coordinates. The worker pins the
layout just before submitting AX while preserving all app, lock and touch history from before launch.
When the first scan already requires comparison, only the replacement needs the final direction check.
If the launch animation left no proof of stillness, or a layout event arrived, one more scan before contact
must agree on the app root, screen contents and selected buttons. Each scan must pass the app and event checks
before a selector can see the text or save candidate points. The comparison also checks the root and contents
before selection. No input is retried.

The worker selects every button and checks overlap and orientation before the first down. A missing name,
a target needing its own reading or a point in the top 8% prevents all the taps. Each down still checks
permission, exclusions and the expected app. A listener that becomes ready during the first scan guards
the sequence from the first down. A reported touch, lock, app or layout change, a gap or a handover
invalidates the selection. A listener check after lift confirms delivery only.

Each contact still sends its own up. In a fixed row the fresh monitor reply requested after the
last up also confirms connectivity. A cached publication or an earlier request cannot do this.
If the row stops early or that reply is missing, the worker checks the release separately before
returning control. A failed check queues the last up for retry and leaves the release unconfirmed.

Video movement cannot distinguish a changing number or a key highlight from a moved key. Neither the
one-screen command nor the Calculator preset inspects frames or reads keys between taps. Both ask for the
direction once after arming. Between presses the worker checks the local listener log, even before the first
process list arrives. A layout event stops the row without another direction or accessibility query.
An unreported half turn can send the remaining presses to the old positions. The preset compares direction
and key positions at the end and reports an uncertain result if they differ. A turn and return can be missed.

For the initial keypad scan, a managed reader needs an independent closing list when the monitor
has no trusted AX root yet. A question before the scan cannot detect an unreported switch during it.
Once the reader knows the root, the same reconciled monitor can cover a quick scan on its own.
If the listener reconciles only after the keypad scan, the result still needs its own closing
process list even without exclusions. Two bundles can share the same AX display name.

For `taps --read` the next request gets one fresh identifier scan. A continuous listener supplies the
opening app check. Every result scan closes with an independent process list and lock check,
even when no display handle was available and the exclusion list is empty. The direction at the
start and end of the scan must match the row. With that listener the worker allows 300 ms from
the last lift for feedback, including time spent confirming delivery.
Overlapping highlights may still be moving then. With a candidate display handle the worker waits
up to another 500 ms for the same stream to settle, checking the listener throughout. If motion
persists it skips the identifier query. The worker can use the complete result if the same
monitor and foreground cover the row and scan, the AX root matches and the layout stays fixed during
the scan. Missing identifiers or elements rule out a moving result even when the protected-app
list is empty. Without that evidence, motion still prevents handing out the text. Unconfirmed cleanup
always fails. Even a refused result replaces the scheduled post-input refresh.

The result must also have the AX app name from the screen that supplied the points. A process-local hash
allows this comparison without keeping the name. A different root vetoes the reading even if both app
checks agree. While the listener awaits its first process list, its event log can already disprove continuity.
The worker checks that log from before the last down through the result scan, including a visit to another
app and back. A layout event invalidates fixed points. An ordinary `run` can select the next name again on
the new layout, but still stops on app changes.
Even when the first process list is pending, a layout change after the last point and before the
result scan no longer invalidates spent coordinates. A layout change during that scan still vetoes it.

The connection's `FrontState` owns the active listener, foreground services and most recent list.
The Instruments `runningProcesses` call returns the full list. The host filters it after receipt.
There is no fixed one-second wait. Lockdown checks the lock concurrently. Direct callers waiting
for the same dispatch share a request. The connection generation and listener counters must
still match before updating the process cache and publishing the response. Both waiters check
again when they consume the answer, including one that resumes late. A listener replacement,
touch, lock, unresolved event or foreground change invalidates earlier samples.
An invalidated answer is discarded. When confirming an action, the worker can observe again
within the settling window without using the single retry for a service failure. This does
not retry the action or relax any direct check before input.
After dispatch a new security check cannot join it, because
the answer may describe the screen before a later input or AX dump. A recent answer can serve a
status or pre-launch observation for up to two seconds from submission on the same live, reconciled
generation.
Heartbeats never extend that time. Before preparing Home only the lock is needed. Home retains
the old app for Back. Even without a reconciled view, each standalone Home press checks the
lock independently after preparation, spacing and permission. An active listener may still
be getting its first list or settling the previous transition when Home starts. After the
press, the worker gives the first change up to 500 ms to arrive. A verified transition to Home
and a subsequent lock heartbeat can finish the command while notifications are still arriving.
An unchanged, reconciled Home view needs no transition. A lock, gap or ambiguous history still
takes the ordinary confirmation path. Lock and release checks do not fetch a process list.

The AX decoder processes one element at a time and borrows the nested archive bytes. It still
checks the entire tree. Filtering the dump down to the requested keys would miss overlapping
controls and secure fields. The observed protocol has no key-only query.

The AX service sends one start request. A quick read accepts the first usable dump. A full result scan
waits for identifiers on that same connection because the displayed number can occur only in an
identifier. The service must confirm cleanup. With a 2,377 ms identifier scan and a 1,100 ms independent
closing check, these two calls alone take 3,477 ms. Reusing the resulting map saves the next scan.
It cannot make a fresh protected result available within a second at these device timings.

When a reconciled listener covers the keypad scan and the whole row, the worker can instead
ask for the display's `Identifier` on that listener using [the attribute query](screen-reading-protocol.md#54-reading-attributes).
With decoded video the worker compares post-lift app pixels over 150 ms even when the motion
detector reports no flicker. This comparison includes the bottom strip. The same picture
must also match the original keypad if the scan supplied an AC candidate. A persistent key
change requires a full reading. Only a numeric `StandardInputView;value:` reply qualifies.
The response contains just that element.
A new process list checks the bundle even without exclusions because an identifier has no AX root
and a heartbeat can miss a switch. Lock and orientation checks run alongside the list.
In `one_display_question_replaces_the_result_dump`, a simulated 240 ms query and a 150 ms
closing check take 390 ms with no video. With a 1,011 ms closing check the same calls would
take 1,251 ms. The display query and its timing still need verification on a phone.

For the iOS 27 trace at `94c7d0a0`, the 231 ms launch, 1,597 ms initial dump and 145 ms
direction check alone total 1,973 ms. With the 300 ms animation interval and a one-second independent
process query, the watched launch replay takes 3,273 ms to first contact. Its protected result takes a second
process query in addition to the result dump, which alone took 2,322 ms in the trace.
Removing the second Clear scan and direction check saves
1,664 + 343 ms and 1,617 + 151 ms of calls respectively, before allowing for decoder warmup.
These differences are estimates from the old trace. They are not new device measurements.

The iOS 27 trace for ten taps contained one initial scan and two before each of the next nine taps.
The previous batch selected each name separately. A changed or undated video invalidated the previous
selection, and a scan without evidence of stillness could require another scan before contact. Those 19
scans took 31,026 ms. The separate identifier request used the ordinary comparison path. Two scans
and three foreground checks took 7,856 ms including overhead.

In the paused-clock test `changing_digits_and_highlights_do_not_interrupt_the_row`, the display changes
at each lift. One 1,662 ms scan supplies all ten positions. The first down to last lift takes 860 ms,
with 50 ms of contact and 40 ms between contacts. Delivery brings that to 910 ms. The final reading takes
3,609 ms including one 2,359 ms identifier scan and one 1,000 ms foreground question. These are simulated
times. The new path still needs measurement on the phone.

In `the_last_highlight_can_outlive_the_start_of_the_identifier_scan`, the ten contacts span 1,100 ms.
The 148 ms delivery check leaves 152 ms of the 300 ms drawing interval. The single 2,393 ms AX scan
and the 1,011 ms closing list return the identifier for 6,912 at 3,704 ms after lift. Previously,
the worker waited for a new movement after lift even though the highlight was already in progress.
That left 852 ms after delivery before AX, and a moving start invalidated the reading. The overdue
background refresh could then start and be canceled by the command's check after refusal.
These are simulated timings. The device call log does not identify individual process notifications.

The paused-clock test `a_late_launch_and_listener_finish_before_the_first_down` starts at Home. With a
1,637 ms or 1,041 ms launch confirmation, the first down comes at 5,688 ms or 5,169 ms respectively.
The independent check before AX takes 918 ms or 992 ms. Both cases use one pre-launch question,
three after launch, one initial AX scan and one result scan.
There are no reads between the ten contacts. These times include a simulated 50 ms initial question
and exclude real connection and launch latency. With a continuously monitored keypad,
`an_open_and_its_keypad_share_one_arm` uses just the launch confirmation. Without a listener the
first quick read in `timed_first_read_after_open` again takes 2,150 ms for two lists and one scan.

The earlier paired simulations below used the same fake phone before and after listener reuse. The monitor test starts
with a delivered 150 ms screen and excludes that first screen from the input time. The phone takes 1,000 ms for a
process list, 50 ms for a monitor reply and 50 ms for contact. Arming and orientation add no simulated delay.
The capture test assigns 3,156 ms to each picture. The open lookup test runs the CLI against a fake service with
a two-second installed-app list. Only that row uses host elapsed time.

| Operation | Before (ms) | After (ms) | What changed |
| --- | ---: | ---: | --- |
| Resolve `Calculator` for `open` | 2,014 | 0 | Use the reserved name directly, one list to none |
| First quick read after open, stable video without a listener | 2,150 | 1,150 | One scan in both cases, two foreground lists to one |
| Open and tap by name after a used picture | 4,356 | 1,200 | One redundant picture comparison to none |
| Ten preset taps, delivery included | 6,250 | 910 | Shorter gaps and monitor replies instead of blocking process lists |
| Same preset with preparation and final check | 12,700 | 1,060 | Three arms to one, twelve lists to none |
| Ten named batch steps | 70,450 | 1,000 | Twenty arms to one, no extra scans or process lists |
| Ten separate named requests through `sent` | 3,500 | 500 | Twenty additional scans to none |

With the first-contact check, `timed_calculator_taps` supplies a new frame every 40 ms and changes
the display after the last lift. Including the first 40 ms wait, the preset and its final check take
1,900 ms, the batch takes 1,040 ms and ten separate requests take 540 ms. Only the preset reads the
keys again after the last lift. Its 150 ms key scan overlaps a 1,000 ms direct foreground query,
so the checked result is ready 1,000 ms after lift. A changed app or missing reply still leaves
the unconfirmed taps unknown.

Run `cargo test --locked --test control calculator:: -- --nocapture` and
`cargo test --locked --test cli --test presets timed_open -- --nocapture`. The tests verify the contact order
and simulate the arithmetic for `1234+5678=6912`. They do not measure an iPhone. The extra time for a real
connection, animations, IPC and a final reading depends on the device. A missing or interrupted listener
can require more scans and foreground questions. Inspect the final display before relying on the result.

### Checking a turn

The implementation uses the interface orientation reported by SpringBoardServices. A layout notification
can invalidate a row but does not supply a direction. No dedicated rotation notification has been verified.
While video is already open, a newly settled scene can trigger a direction check between foreground
queries. A new request can interrupt that check. It supplies a hint to the owner and the usual filtered events.
A still picture checks the direction before and after capture. Touch preparation checks it again before input.
Even without a picture, a batch keeps the direction from its first name check. A slider keeps the same direction
through corrections and the final read.

The [coordinate assumptions](screen-tree-format.md#how-to-confirm-the-orientation) and both landscape directions
were exercised with simulated screens. [Device verification](../contributors/verification.md#screen-rotation)
is still open. Earlier timings below predate these additional queries.

### From reading a screen to checking a tap

When building an element, `Element::new` checks each name and identifier for sensitive text at most once. The decision lasts only for that element. A label too long to classify still hides the field value. The other label can still tell us to hide copies elsewhere on the screen.

A temporary release build used the fake in `tests/control.rs` with one button and 511 text items, each with a name and identifier. Each trial read the tree, requested a checked tap using that screen ID and verified an expected label change in a fresh tree after lift. The fake delayed each tree read by 5 ms, each app query by 1 ms and touch preparation by 2 ms.

The table shows the median and 95th percentile in milliseconds across 200 matched pairs per connection state, alternating which build ran first. Elapsed times start at the first read. CPU is process time through verification. These are host measurements with simulated delays. We did not measure an iPhone.

| Connection | Version | First tree | Finger down | Verified change | CPU |
| --- | --- | ---: | ---: | ---: | ---: |
| First | Before | 26.4 / 38.1 | 60.0 / 83.9 | 152.4 / 195.4 | 42.6 / 64.9 |
| First | After | 17.3 / 26.5 | 43.9 / 58.5 | 127.3 / 151.4 | 20.6 / 36.1 |
| Reused | Before | 24.6 / 43.9 | 59.4 / 96.1 | 150.8 / 206.7 | 42.9 / 61.1 |
| Reused | After | 17.6 / 25.2 | 44.6 / 61.8 | 131.0 / 153.7 | 21.2 / 37.8 |

Both versions completed every trial with one tap, no timeouts and no captures. Each made two tree reads, five app queries and one final orientation check before touching the screen. A separate count showed 3,584 calls to `names_a_secret` per tree before and 1,536 after, including the check of each empty value. No network traffic was generated by the fake.

## Pairing without a cable

Made from the public API in `remote_pairing` of idevice (`PairableHost`, `PairableHostInfo`, `PAIRABLE_HOST_SERVICE_TYPE`) and the comments in its source. The announcement uses the `mdns-sd` crate and its documentation. The pretend iPhone in the tests was made by following the computer's side of the code in idevice in reverse. A real iPhone (iPhone 13 Pro Max, iOS 27.2.1) and a Mac also paired with the first code, and that file connected over Tailscale.

Each pairing makes a new name (identifier). `RpPairingFile::generate` in idevice makes the same identifier from the same text, so every computer would have the same name. Whether iOS removes an earlier pairing with the same name was not checked.

It listens and announces over IPv4 only. The Tailscale address is not announced.

## To check on a real iPhone

- Whether the Developer Mode menu shows on an iPhone that was never connected to a computer, and whether it can be reached away from the Wi-Fi after pairing.
- If a press or a lift is not done in time, that connection to the service is dropped and a lift is sent on a new one. Check whether iOS takes this lift and raises the finger. Since cancelling is heard at once now, this may happen more often.
- Whether the `state` values and the delay of the news are the same on other iPhones.
- Whether checking the app in front takes less time now, and whether double taps work.
- Whether mounting the image waits for the unlock on a locked iPhone.
- Whether the second press of Home and the new way back work, and whether pressing Home closes an open Control Center.
- Whether iOS accepts a lift sent on a new connection, and whether it lifts the finger by itself when the connection breaks.
- Whether the iPhone's screen stream ends after `Control::close`.

- Every reading asks for the orientation of the screen, with `SpringBoardServicesClient::get_interface_orientation` of idevice. Only `1` for upright was seen. Sideways was not checked yet.
- The name of the first element tells whether the screen belongs to an app. On a real iPhone, that name was a single space for the Home Screen, Control Center, Notification Center and the app switcher.

## Current setup and batch support

See [the setup reference](../reference/setup.md) for Developer Mode guidance and
[batch commands](../cli.md#several-steps) for named elements. Scrolling to an element and
batch selection were checked with a simulated iPhone.
