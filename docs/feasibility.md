# Feasibility

As of 2026-12-24. The iPhone for the tests was an iPhone Air with iOS 27.2.1. **This is a record of that day.** The [command line](cli.md) and the [control module record](spec/sources-control.md) say what changed since.

"Confirmed" means that we ran the code of this repository on a real iPhone or a simulator. "From documents" means that we read the documentation, issues or source of other projects.

## Summary

| Question | Answer | Evidence |
| --- | --- | --- |
| 1. Can idevice start the runner on iOS 27? | Probably | Only from documents |
| 2. Does the runner stay alive without the cable and the tunnel? | **Unknown** | The evidence disagrees |
| 3. Can it be reached at the Tailscale address, also after locking and changing apps? | Unknown for the runner. **The way without an installation works. On cellular, only a connection that was opened on Wi-Fi goes on** | Confirmed |
| 4. How to sign, install and renew with a free Apple ID on the three systems | Xcode on a Mac, iloader and SideStore on Windows and Linux | Only from documents |

**Two findings affect the design.**

- iOS 27 has built-in developer services that capture the screen and tap without an app on the iPhone, and they work over Tailscale without a cable. This way does not need question 4.
- **On cellular no new connection can be made, but one opened on Wi-Fi goes on after a change to 5G.** So a program on the computer has to keep the connection open. When it breaks away from home, it cannot be opened again until the iPhone is back on Wi-Fi. If this gap becomes a problem, a runner is needed.

## Results of the way without an installation (A) on a real iPhone

The full record is in [observations.md](observations.md). We tested from a Mac. On Windows and Linux only the build and the tests were checked, and no iPhone was connected.

| Situation | Result |
| --- | --- |
| Cable | Status, capture, tapping and opening apps work |
| No cable, same Wi-Fi, Tailscale address | All of the above work. Through a Tailscale relay, a capture took about 4 to 9 seconds and a tap about 3 to 4 |
| Screen locked | Connecting and capturing went on for about a minute and a half. Captures slowed down to 19 to 25 seconds. The connection did not break after unlocking. Tapping while locked was not tested |
| Wi-Fi off, on cellular, new connection | **All 29 tries in 2 minutes were refused.** Tailscale ping worked at the same time |
| Wi-Fi off, on cellular, connection opened before | **Capturing and tapping worked for about 3 minutes.** Once it stalled for about a minute at the change |
| Wi-Fi on again | It came back by itself |

On cellular the network was alive and only the control port (49152) refused. So we assume that iOS closes this port without Wi-Fi. The `ohand` committed now connects again for each command, so it cannot be used on cellular. Keeping the connection was only built as a test.

### Text input

- Keyboard input follows the keyboard chosen on the iPhone. Sending `wifi` to the Korean keyboard gave `쟈랴`.
- Pasting puts in Korean and English exactly. But **iOS asks to allow the paste every time.** The question came all four times, and the text went in only after a person allowed it. `ohand type` ends as a success even while the question is there.
- `ohand` does not press this button for the user, because iOS shows the question to get a person's consent.

**We also found a way that works alone.** Pressing the keys in the order of the Korean keyboard and changing between Korean and English with Control-space put in "안녕 wifi" exactly, without a question. In another sentence one space was lost. We tried it twice. This is [to be implemented again](clean-room.md), so the committed `ohand` does not have it.

### Lost taps

Some taps end as a success but do not show on the screen. After the fix that waits for the screen stream, one was still lost on cellular. **The committed code still has this problem.** Input gets no answer, so an agent has to check the screen after a tap.

### Automatic restore after a restart

**It can be restored without a cable, but not with the committed `ohand`.** On a restarted iPhone, restore code identical to the committed code stopped without an error. A fixed test build mounted the developer disk image (DDI) in 71 seconds. The iPhone has to be unlocked meanwhile. Details are in the [observations](observations.md#restart) and in [without-ddi.md](without-ddi.md).

- Confirmed: mounting the image over the cable with idevice and without Xcode, and downloading the image and keeping it on the computer.
- Not done: getting a new signature from Apple's server and mounting the image without a cable.

## 1. Starting the runner

### One of our assumptions was wrong

From [appium#22636](https://github.com/appium/appium/issues/22636) we thought that starting it through a RemoteXPC tunnel would work. But the same issue has a report that **starting it with RemoteXPC failed with the same error (Code 10300)**. On the same device, `xcodebuild` started it. There is also a report of a failure on iPadOS 26.6, which is not iOS 27.

The difference may be the test session and not the tunnel. `xcodebuild` starts the process, opens a session with `testmanagerd` and gets the authorization too. This is an assumption and needs a check on a real iPhone.

### idevice

- From documents: `XCUITestService::run` opens two connections to `testmanagerd`, starts the runner, authorizes it and then begins the test. It does more than start a process.
- From documents, weak evidence: the author of [idevice#125](https://github.com/jkcoxson/idevice/pull/125) wrote that the runner starts on an iOS 27 device. It is a comment on a pull request that is not merged, and the maintainer postponed the review.
- Not done: starting it on a real iPhone.

### The three systems

- From documents: the tunnel and TCP are handled inside the program (`create_software_tunnel`), so neither administrator rights nor a driver for each system is needed. Connecting to the device needs usbmuxd. macOS includes it, Windows gets it with the Apple Devices app and Linux with the `usbmuxd` package.
- Confirmed: the build and the tests pass on macOS. The CI of this repository checks the builds for Windows and Linux. That means that it builds, not that an iPhone was connected on those systems.

### go-ios

- From documents: it uses the same order with `testmanagerd`. [SideTap](https://github.com/ucsandman/SideTap) wrote that it uses a runner on Windows with a free Apple ID and go-ios.
- Not done: running it with a real iPhone. We will try it if idevice fails.

## 2. After the cable and the tunnel are gone

The evidence points both ways, so this cannot be answered without a real iPhone.

- It may die: go-ios ends the runner explicitly when the connection breaks. The runner is bound to its `testmanagerd` session, and the session runs over the tunnel.
- It may live: [iCTRL](https://github.com/OpenMinis/iCTRL) wrote that it starts the XCUITest runner by **tapping it on the Home Screen** and keeps it running without a computer. The DDI has to be mounted then too.

The order of the tests is as follows. They are split to tell the causes apart.

1. Leave the cable in and only end `ohand start`. If the runner answers, it survives the end of the session.
2. Unplug the cable.
3. If it dies in 1, start the runner from the Home Screen and look again.

If all of this fails, the way with a runner has to keep the computer and the iPhone connected all the time.

## 3. Reaching the runner over Tailscale

- From documents: WebDriverAgent listens on every network by default. So we build it with `runner/tailscale-only.patch`.
- Confirmed (iOS 26.5 simulator): the changed runner only answers at the Tailscale address and refuses the LAN address. [Detailed results](security.md#risks-of-a-runner-b)
- From documents: the runner is an HTTP server of its own and has nothing to do with the control port of A. So it may work on cellular. This is an assumption, and it has to be checked whether iOS ends the runner when it changes to cellular.
- From documents: iCTRL wrote that the runner does not stop when the screen is off, and that reading works. It cannot enter the passcode of a locked screen, so a person has to unlock it before an app can be controlled.
- Not done: reaching it at the Tailscale address on a real iPhone, with a locked screen, after changing apps and after a change to cellular.

Tailscale on the iPhone is a VPN. iOS can only turn on one VPN at a time, so it cannot be used together with LocalDevVPN below.

## 4. Free Apple ID

A free account has fixed limits. According to [Apple](https://developer.apple.com/support/compare-memberships/), it allows 10 app IDs and 3 devices, and they expire after 7 days. According to the [SideStore documentation](https://docs.sidestore.io/docs/faq), one device can have 3 such apps, and SideStore counts as one.

| Where | First installation | Renewal after 7 days |
| --- | --- | --- |
| Mac with Xcode | `scripts/install-runner-macos.sh` | Run the same command again |
| Windows, Linux, Mac | Install SideStore with [iloader](https://github.com/nab138/iloader), then the runner's IPA with SideStore | SideStore renews it on the iPhone |

Three things to know:

- **The test bundle inside has to be signed too.** If `PlugIns/*.xctest` in the runner is not signed, it installs but closes right after it starts. SideTap wrote that Sideloadly leaves this out, and iCTRL that the latest SideStore does it. We could not check it with our runner.
- **Renewing with SideStore needs LocalDevVPN.** Tailscale is disconnected during the renewal. Do not expect a fully automatic renewal.
- **A person has to do the renewal.** `ohand` does not take an Apple ID, a password or a verification code. With [isideload](https://github.com/nab138/isideload) (MIT), it could sign on all three systems by itself, but it would have to handle account data, so we left it out.

What was confirmed and what was not done:

- Confirmed: WebDriverAgent v16.15.3 builds without a signature in Xcode 26.6. The `Frameworks` outside in the app are removed, because from iOS 17 on the XCTest of the device has to be used.
- Not done: signing, installing, trusting and renewing after 7 days with a real account. `install-runner-macos.sh install` was not run to the end either.

## What was confirmed with `ohand` that day

| Command | A native | B runner |
| --- | --- | --- |
| `status`, `screen --image`, `tap` | Real iPhone | Tested with a pretend server |
| `open`, `lock` | Real iPhone | `open` only compiled, `lock` not supported |
| `type` | Real iPhone. A person has to allow the paste | Tested with a pretend server |
| `screen` (read as text) | Not supported | Tested with a pretend server |
| `pair` | Real iPhone | Does not apply |
| Automatic image restore after a restart | **Hangs.** Only the fixed test build worked on a real iPhone | Does not apply |
| `start` | Does not apply | Only compiled |

For this study, `ohand serve` was only checked with a pretend iPhone, on this computer's real Tailscale address. Later, an agent on another computer used the Calculator of a real iPhone through it once. A real Tailscale on Windows has not been checked.

## What the owner has to do

1. To test the runner, run this on a Mac and sign it yourself.

   ```sh
   scripts/install-runner-macos.sh prepare com.example.ohand   # change it to an ID of your own
   # choose the Team of WebDriverAgentRunner in the Xcode that opens
   scripts/install-runner-macos.sh install
   ```

2. Trust the developer in Settings > General > VPN & Device Management.
3. Decide whether to [keep downloading the developer image from a public mirror](without-ddi.md#where-the-image-comes-from).
