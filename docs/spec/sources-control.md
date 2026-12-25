# Control module: sources

`src/control/` and `src/image_restore.rs` were written from the sources below only. The source, documentation, issues and pull requests of similar tools were not opened.

## Sources read

| Source | What was taken from it |
|---|---|
| `docs/spec/device-control.md` on the branch `oobg/cleanroom-spec` | Features and acceptance criteria |
| [Observations on a real iPhone](../observations.md) | How the app in front is reported, the key order of the 2-set Korean keyboard, Control-space, the lost space, how long a connection stalls before it goes on |
| The section on [restarts](../observations.md#restart) in the observations | Only one connection to the image service at a time, the signature that stays, the refusal while locked, 71 seconds |
| `src/`, `tests/` and `runner/` of commit 84289b0 | Connecting over Tailscale, the screen stream, the clipboard, and that carriers use `100.64.0.0/10` too |
| [idevice](https://github.com/jkcoxson/idevice) 49e95846 | Touch reports, making and removing a virtual keyboard, listing and opening apps, captures, asking for the running processes, reading lockdown values, checking and mounting the image, how errors of the image service are converted (`lib.rs`), that dropping a stream closes it in the background (its library `jktcp`), showing the Developer Mode menu (`amfi.rs`), the note that input only works with a screen stream, the English key codes and the drag interval in `tools/src/hid.rs` |
| jktcp 0.1.8 | A service connection breaks after 5 retransmissions, and the tunnel stays |

The layout of the 2-set Korean keyboard and the arithmetic of Unicode Hangul syllables come from general knowledge of public standards (KS X 5002, Unicode section 3.12). Tests check them against `dkssud` → `안녕` ("hello") and `wifi` → `쟈랴` (no word) from the observations.

Some comments in idevice mention the names and behavior of other tools. Those tools were not opened.

## Confirmed on a real iPhone

Tested on 2026-12-24 with one iPhone, a Korean and an English keyboard, over Tailscale. Text went into the search field of Settings and was checked with captures.

| Test | Result |
|---|---|
| `runningProcesses` 응답 | `foregroundRunning`과 `bundleIdentifier`가 있음. 홈 화면에서도 `SpringBoard`, `AccessibilityUIServer`, `InputUI`가 앞에 있다고 나옴. 위젯이 있는 홈 화면에서는 `WidgetRenderer_Default`(`com.apple.chrono.WidgetRenderer-Default`)도 나옴(iPhone 13 Pro Max에서 확인) |
| `IndigoHidClient`로 보낸 키 | 화면이 한글 자판이어도 영문이 들어감. 키 간격을 늘리거나 지구본 키로 자판을 바꿔도 같음 |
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

**No value was found that tells about Control Center.** So input is only sent when the reading of the screen says that nothing covers it, or when the caller names the newest capture, taken within 60 seconds, after looking at it.

Why spaces get lost is not known. We assume that the notice about the changed keyboard swallows them while it is shown.

## Still assumed

These are not stated as facts until they are confirmed on a real iPhone.

| Assumption | What happens if it is wrong |
|---|---|
| Korean key combinations that are not in the checked sentences also behave like the model in `keys.rs` | Other letters can go in |
| On other iPhones too, only the three system screens above are always reported as in front | The app in front is not known, so no input is sent |
| Control Center does not open within 60 seconds after a capture | If it is open, a switch can be pressed |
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

On a real iPhone, one check of the app in front took 1.5 to 2.0 seconds, so waiting at every tap made 6 taps take 14 seconds. So when steps that each tap a point once follow each other, only the first tap waits for the answer before it and the last one for the answer after it. In between, the checks run at the same time as the taps.

| Rule | Value |
|---|---|
| Taps that can still go out after the app changed | At most 3 (`Limits::quick_taps`). Before, it was 1, when the change came between the check and the tap |
| Waits for the answer when the last check that said the app is right is older than this | 3 seconds (`Limits::fresh`) |
| Time between taps | 150 ms (`Limits::tap_gap`), assumed |

Only taps that were followed by an answer that the app is right are noted as sent. The others are unknown. The batch is reported as stopped at the first of them, and `Stopped::more_sent` has the number of the rest. On devices where the screen tells about Control Center, and on those that hide the app in front, every tap is checked as before.

A batch of 6 taps was measured twice on a real iPhone (2026-12-24, relayed connection, when the limit was still 6).

| Measured | Screen stream open | Closed |
|---|---|---|
| From the first touch to the last lift | 1.16 s | 1.16 s |
| From the request to the capture at the end | 4.6 s | 7.7 s |
| 6 single taps without a batch and without captures | 9.0 s | 11.5 s |

Then the limit was lowered to 3, and the app was checked while the stream opens. Measured again over the same kind of connection (2026-12-24):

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

`seen` rests on the screen stream that is already open for the tap. According to `display_stream/rtp.rs` and `hevc.rs` in idevice, the iPhone sends HEVC over unencrypted RTP. The video is not decoded. Only the bytes of each frame are counted.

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
| A change that came sooner than the measured round trip (or 100 ms after the touch, if not measured yet) | Not used as evidence for that tap |

Taps in a batch are only reported up to `sent`, because in a quick row nobody can tell which tap changed the screen. The whole batch is reported with one `input.batch`. A clock or a moving picture can look like a change too, so `seen` does not prove that the tap caused it.

## Swipes and single keys

**None of this was confirmed on a real iPhone.**

- A swipe is sent in parts between two points, one every 16 ms.
- Return, delete, tab and the arrow keys are sent with the same virtual keyboard as text. Attaching and removing it takes a few seconds each time.
- Home, lock and volume are sent with `IndigoHidClient::send_button` of idevice. They use the usage numbers of the USB HID consumer page (lock 0x30, home 0x40, volume 0xE9 and 0xEA). `native.rs` in this repository already used the one for lock. The others are known to us as standard numbers and have to be checked on a real iPhone.
- Home and lock are sent from any app, but not while the iPhone is locked, so that they do not wake it. After an input that ended as unknown, one has to look at the screen first, as with any other input.

## How often the app in front is checked

### 아이폰이 알려 주는 방식

입력을 준비하면 연결 하나를 열어 아이폰이 보내는 앱 바뀜 알림을 듣습니다. 입력 중에 다른 앱이 앞에 왔다는 알림이 오면 그 자리에서 멈춥니다. 서비스 이름, 연결 순서, `deviceSetAppMonitoringEnabled:`, `hostAppStateChanged:`, `deviceApiVersion`은 [화면 읽기 규격](screen-reading-protocol.md) 3, 5, 6절에서 왔습니다.

- 알림은 바뀐 것만 알려 줍니다. 처음에 무엇이 앞에 있는지는 프로세스 목록으로 압니다.
- `state`가 8이면 앞에 있는 것으로 봅니다. 아이폰 두 대에서 본 값입니다. 첫 아이폰에서는 앱 사이를 오간 25번 가운데 화면이 자리 잡은 20번 모두 프로세스 목록과 답이 같았고, 알림이 늘 먼저 왔습니다.
- 0.25초마다 `deviceApiVersion`을 물어 연결이 살아 있는지 확인합니다. 이 답은 연결이 살아 있다는 것만 말하고, 앱이 그대로라는 증거는 아닙니다. 알림이 늦게 올 수 있기 때문입니다. 잠금은 알림에 없어서 이때 함께 묻습니다.
- 마지막 확인이 1초보다 오래되면 입력을 멈추고 다시 묻습니다. 3초 동안 답이 없으면 듣기를 끝내고, 아래의 묻는 방식으로 돌아갑니다. 서비스가 없는 폰도 같습니다.
- 알림이 빠졌을 때를 대비해 5초마다 프로세스 목록과 맞춰 봅니다. 입력이 방금 물어 받은 목록이 있으면 그것을 쓰고, 입력이 묻고 있거나 답을 받은 지 2초가 안 됐으면 기다립니다. 연결한 뒤 처음 받는 목록도 같고, 그 목록은 2초 뒤에 한 번 더 맞춰 봅니다. 목록이 5초 안에 오지 않으면 듣기를 끝내고 아래의 묻는 방식으로 돌아갑니다. 다만 알림이 켜진 뒤에 물은 목록만 씁니다. 목록 하나에 1~3초가 걸려서, 따로 받으면 입력의 물음이 그만큼 줄을 섰습니다.
- 무엇이 앞에 있는지 분명하지 않으면(예: 두 앱이 함께) 멈추지 않고 프로세스 목록으로 다시 묻습니다.
- 입력 준비를 끝내면(마지막 요청 뒤 30초, 또는 오너가 조작권을 가져갈 때) 알림도 끕니다.

글을 넣는 도중에 홈 화면으로 보내, 그 뒤로 나간 키를 세었습니다. 6번씩 재서 알림이 없을 때는 10~61개(평균 28개), 알림을 쓸 때는 6~26개(평균 13개)였습니다. 알림이 없을 때의 61개는 아이폰의 목록이 바뀐 앱을 늦게 보여 준 것으로 짐작합니다.

### 물어보는 방식

알림이 얼마나 늦는지는 iPhone 13 Pro Max(iOS 27.2.1)에서 명령을 보낸 때부터 20번씩 쟀습니다.

| 바뀜 | 첫 알림 | 마지막 알림 |
| --- | --- | --- |
| 앱에서 다른 앱 | 0.26~0.41초 | 1.05~1.14초 |
| 홈 화면에서 앱 | 0.18~0.35초 | 같음 |
| 앱에서 홈 화면 | 0.47~0.72초, 연결한 직후 한 번 1.66초 | 1.15~1.2초, 연결한 직후 한 번 2.38초 |
| 앱 전환 화면에서 홈 화면 | 0.46~0.73초 | 2.6~2.82초 |

그래서 이렇게 판단합니다.

- 다른 앱이 왔다는 알림은 바로 믿고 멈춥니다. 알림이 없다는 것은 2초 전까지의 일에만 증거가 됩니다. 글자를 칠 때는 1초 전까지로 봅니다. 다만 연결의 첫 알림을 쓴 뒤 5초 동안은 글자도 2초입니다. 이보다 늦은 알림은 잡지 못합니다.
- 첫 알림부터 1.5초 동안 새 알림이 없을 때까지는 바뀌는 중으로 봅니다. 한 번 바뀔 때 알림 사이가 0.8초까지 벌어졌습니다. 그동안 온 것은 증거로 쓰지 않고 아이폰에 묻습니다.
- 입력 전에는 화면이 2초 넘게 멈춰 있었고 알림도 없었으면 묻지 않습니다. 그 밖에는 묻습니다.
- 부른 쪽이 앞 앱을 물을 때와, 막을 앱(`keep_out`)이 있을 때 화면 글과 사진을 내주기 전에는 늘 아이폰에 묻습니다. 알림이 없다는 것은 여기서 쓰지 않습니다.
- 입력한 뒤와 묶음 안에서는 바로 묻고, 그 답과 2초가 지난 알림 가운데 먼저 온 것을 씁니다.

글자를 넣는 동안에는 맞는 앱이었다고 밝혀진 때 뒤로 키를 30개까지만 보내고, 넘으면 누른 키 없이 기다립니다. 알림이 1초 안에 온다고 볼 수 있을 때는 3초마다 한 번만 묻습니다. 그 밖에는 앞에 있는 앱도 0.1초마다 묻습니다. 3초 넘게 걸린 답은 치지 않으며, 두 번 이어지면 멈춥니다.

같은 아이폰의 계산기와 메모에서 번갈아 잰 시간의 중앙값입니다. 글은 매번 새로 연결해서 넣었고, Mac의 부하는 13~24였습니다. 알림 없이 섞인 글을 넣은 세 번 가운데 두 번만 27과 31이었습니다. 섞인 글은 한글, 영어, 기호 221자이고 자판을 8번 바꿉니다.

| 일 | 잰 횟수 | 알림 없이 | 알림을 쓸 때 |
| --- | --- | --- | --- |
| 누르기 하나(`seen`까지) | 48번씩 | 1.2초 | 1.2초 |
| 누르기 9번 묶음 | 6번씩 | 7.1초 | 6.8초 |
| 한글 두 글자 | 5번씩 | 5.6초 | 5.8초 |
| 한글 23자 | 5번씩 | 8.1초 | 8.4초 |
| 섞인 글 221자 | 3번씩 | 35.9초(34.5~47.5) | 32.7초(30.1~32.7) |

섞인 글에서 앱 확인을 기다린 시간은 4~5초입니다. 나머지는 거의 키와 자판 바꾸기입니다. 짧은 글은 연결한 직후라서 알림이 아직 증거가 되지 못해, 알림이 없을 때와 똑같이 묻습니다.

아이폰은 앞 앱을 묻는 물음에 한 번에 하나씩만 답합니다. 그래서 다음 물음은 앞의 것이 끝날 때까지 기다리고, 답이 얼마나 오래됐는지는 그 물음이 실제로 나간 때부터 셉니다.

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

- When a list or an open gets no answer within `Limits::open`, the module asks once what is in front. If that is answered and the iPhone is not locked, the reason is `AppsSilent`. An app that came to the front after all does not count.
- `Control::are_apps_silent` remembers it until anything about apps is answered, or until there is a new connection.
- A list of apps is not cut off when its caller leaves, the time runs out, or the owner stops everything. It goes on in the background, and the next request joins it. Nobody waits for it when stopping or taking control.
- `Control::close` cancels it once it has taken 2 seconds in all, before the connection is closed. A new connection in place of a silent one also begins only after it was cancelled.
- After 3 minutes without an end, or when an app was opened meanwhile and it has taken longer than `Limits::open`, the next request cancels it and begins again.

All of this was only tested with a pretend iPhone. A process that is killed closes its connection without waiting.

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

앱 전환 화면이 떠 있어도 앞에 있는 앱의 값이 그대로라서, 묶음에서 앱 전환 다음에는 앱 열기나 홈, 뒤로만 받습니다. 그 전에 본 캡처는 쓰지 못합니다. 막아 둔 앱이 있으면 앱 전환 화면의 그림을 주지 않습니다. 막은 앱의 카드가 보일 수 있기 때문입니다. 홈으로 가거나 다른 앱이 앞에 올 때까지 앱 전환 화면이 떠 있다고 봅니다. 앱 전환 화면을 연 바로 그 앱을 다시 열면, 화면이 바뀐 것을 본 뒤에만 닫혔다고 봅니다.

홈을 뜻하는 누름 사이에는 0.6초를 둡니다. 더 빠르면 iOS가 두 번 누르기로 보고 앱 전환 화면을 엽니다. 0.12초 사이에서는 열리는 것을 봤고, 0.6초는 추정입니다.

With touches prepared, the keyboard on the screen stayed visible.

## Pictures while some apps are kept out

앞에 있는 앱의 답은 사진 앞뒤의 순간만 알려 줍니다. 그래서 막을 앱(`keep_out`)이 있으면, 처음 물은 때부터 사진 뒤 답까지(적어도 사진 뒤 300ms) 화면 스트림이 한 번도 움직이지 않았을 때만 사진을 내줍니다. 움직이는 화면은 1초까지 멈추기를 기다리고, 세 번까지 해 본 뒤 거절합니다. 스트림이 없거나 도중에 끊겨도 거절합니다.

움직이는 화면도, 아이폰이 앱 바뀜을 알려 주는 동안에는 줍니다. 사진 2초 전부터 2초 뒤까지 연결이 살아 있었고 새 알림이 없었을 때만입니다. 나간 사진은 되돌릴 수 없어서 다른 곳의 두 배로 잡았습니다.

Limits that remain:

- The stream only shows the size of the frames. A small change, or one that falls together with a key frame, can be missed.
- `Control::capture` takes no apps to keep out. A picture taken separately before an input does not have this check, so the caller has to check the app in front.
- 300ms와 1초는 실기기에서 정한 값이 아닙니다.
- 오너가 손으로 앱 전환 화면을 열면 알림이 오지 않습니다. 이때는 다른 앱의 카드가 사진에 보일 수 있습니다.
- 막을 앱의 화면 속 화면(PiP)이 다른 앱 위에서 움직일 때도 사진이 나갈 것으로 짐작합니다. 실제 폰에서 확인하지 않았습니다.

If only the process that draws web pages is in front and no app, the answer is unknown and not the Home Screen.

## Reading the screen as text

Made from the [reading protocol](screen-reading-protocol.md) and the [format](screen-tree-format.md) only. The connection is opened with the public API of idevice. DTX messages and the archive format (NSKeyedArchiver) are read by our own code, following the protocol.

- Only one reading runs at a time on one iPhone. If the caller stops waiting, the message to end the reading is still sent. If the end is not confirmed, a warning is left and nothing more is read.
- It waits at most 8 seconds for the first data, and for identifiers at most 3 seconds from the request.
- If there are apps to keep out (`keep_out`), it asks for the app in front before and after the reading, and gives nothing out when that changed or is not certain. An app that changed and came back during the reading cannot be noticed.
- The value of a password field (trait bit 24) and of elements of an unknown type is hidden. Bit 24 was only confirmed on web pages.
- Taps and batches do not use this result yet.
- Calculator, Settings and Safari were read on an iPhone 13 Pro Max (iOS 27.2.1). It took 1.0 to 1.5 seconds until the identifiers were there, and the end was confirmed every time.

## Pairing without a cable

Made from the public API in `remote_pairing` of idevice (`PairableHost`, `PairableHostInfo`, `PAIRABLE_HOST_SERVICE_TYPE`) and the comments in its source. The announcement uses the `mdns-sd` crate and its documentation. The pretend iPhone in the tests was made by following the computer's side of the code in idevice in reverse. A real iPhone (iPhone 13 Pro Max, iOS 27.2.1) and a Mac also paired with the first code, and that file connected over Tailscale.

Each pairing makes a new name (identifier). `RpPairingFile::generate` in idevice makes the same identifier from the same text, so every computer would have the same name. Whether iOS removes an earlier pairing with the same name was not checked.

It listens and announces over IPv4 only. The Tailscale address is not announced.

## To check on a real iPhone

- Whether the Developer Mode menu shows on an iPhone that was never connected to a computer, and whether it can be reached away from the Wi-Fi after pairing.
- 누름이나 떼기 신호가 시간 안에 끝나지 않으면 그 서비스 연결을 버리고 새 연결로 떼기를 보냅니다. iOS가 이 떼기를 받아 손가락을 떼는지 확인합니다. 취소를 바로 듣게 되어 이 경우가 더 자주 생길 수 있습니다.
- 알림의 `state` 값과 늦는 시간이 다른 아이폰에서도 같은지 확인합니다.
- 앞에 있는 앱을 확인하는 시간이 줄었는지와, 두 번 누르기가 되는지 확인합니다.
- Whether mounting the image waits for the unlock on a locked iPhone.
- Whether the second press of Home and the new way back work, and whether pressing Home closes an open Control Center.
- Whether iOS accepts a lift sent on a new connection, and whether it lifts the finger by itself when the connection breaks.
- Whether the iPhone's screen stream ends after `Control::close`.

- Every reading asks for the orientation of the screen, with `SpringBoardServicesClient::get_interface_orientation` of idevice. Only `1` for upright was seen. Sideways was not checked yet.
- The name of the first element tells whether the screen belongs to an app. On a real iPhone, that name was a single space for the Home Screen, Control Center, Notification Center and the app switcher.

## Not made, because there was no source

- Batches that choose elements, and scrolling until an element is found: only tested with a pretend iPhone so far. A single tap from a screen that was read is done by `Control::tap_read`.

## Later

- The guide for the first setup (a command like `ohand doctor`) should show the Developer Mode menu. Without the menu in Settings, the user cannot turn on Developer Mode. It only shows the menu, and the user turns it on and restarts.
