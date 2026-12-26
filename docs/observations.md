# Observations on a real iPhone

Tested on 2026-12-24 with an iPhone Air, iOS 27.2.1, a Korean keyboard and a Mac. The cable was unplugged, and the connection went through a Tailscale relay server.

This document is the evidence behind the specification for whoever implements this again. It holds **only what we saw directly**, not how it was implemented. What we saw in other tools is kept apart in [clean-room.md](clean-room.md).

> "Committed code" here means the code at the time of the test. The image restore was fixed later. See [the control module record](spec/sources-control.md).

## Text input

We put "안녕 wifi" into the search field of the Settings app.

| Input sent | What the iPhone did |
| --- | --- |
| The English keys `wifi` on the Korean keyboard | `쟈랴` was entered. The command ended as a success |
| Set the clipboard, then Command-V, four times | The "붙여넣기 허용" (Allow Paste) prompt appeared all four times. Three different ways of sending the keys made no difference. The two times it was allowed, the text was exact |
| `d k s s u d` in 2-set Korean order, space, Control-space, `w i f i`, once | `안녕 wifi` was entered exactly. No prompt appeared and the clipboard was not used |

- In another test, `1 더하기 2는?` entered the same way lost its second space ([Siri](#siri)). Check the screen after entering text.
- Control-space changed the on-screen keyboard from Korean to English, and pressing it again changed it back to Korean. Only two keyboards were enabled.
- The on-screen keyboard disappeared while the iPhone treated an external keyboard as connected, and came back afterwards.
- The letters on the on-screen keyboard and the label on the space bar show which keyboard is active.
- Double consonants, double finals, single letters such as `ㅋㅋ`, emoji and input fields of other apps were not tested.

## Taps

- Several taps ended as a success without a change on screen. With the committed code, too, the last of four taps was lost on cellular.
- We pressed 1, +, 2, = in Calculator, four taps, once on Wi-Fi and once on 5G with a different test build. All eight arrived, and each took 1.2 to 1.7 seconds. This build used values seen in another tool, so it was not put in the repository.
- Taps and key input arrived even without receiving the screen video.

## Connection

| Situation | Connection that was already open | New connection |
| --- | --- | --- |
| Wi-Fi | Works | Works |
| Wi-Fi disconnected in Control Center (5G) | Continued after stalling for about 1 minute. Capture and taps worked | Always refused |
| Wi-Fi again | Continued after stalling for about 55 seconds | Works |
| Wi-Fi switched off in Settings (5G), about 3 minutes | Did not drop and gave no errors. The slowest capture took 12 seconds. 1+2=3 worked in Calculator | Always refused |
| Wi-Fi again | Continued | Works |

- Tailscale ping worked even while new connections were refused.
- When we first tested the switch, captures went over the 60-second limit several times. Control Center was open on screen, and we also stopped the program in between. The cause cannot be told apart, so we draw no conclusion from it.
- Staying on cellular for long, changing base stations while moving, and the computer going to sleep were not tested.

## Screen capture

- Only PNG was available. Asking for `jpeg` returned an error that the format name was wrong.
- The size depends on the screen. Calculator was 0.2 to 0.8MB, the lock screen 6.5MB and Control Center 7MB. Receiving the lock screen took 19 to 25 seconds.
- Notification banners are captured as they are.

## Lock

- Connecting and capturing worked for the roughly 1.5 minutes the iPhone was locked. The connection did not drop when the owner unlocked it.
- Tapping while locked was not tested.

## App in front

- The list of running apps says which one is in front. It was right with Calculator and with the Siri app in front, and the mark on the app went away on the Home Screen. The Home Screen manager (SpringBoard) and two system screens were always marked too.
- We did not test whether it can tell screens that cover the app, such as Control Center. Tapping without knowing that Control Center is open may flip another switch.

## Siri

| Opened | Result |
| --- | --- |
| `com.apple.campo` (named "Siri AI"), already running | The list of conversations appeared at once |
| `com.apple.campo`, after ending its process | The first capture, about 1 second after the open command ended, showed the list of conversations. iOS had started it again in the background by itself within 3 seconds of ending it, so this was not an open without any process |
| `com.apple.siri` | A black screen with only the status bar. The open command ends as a success, and it is also marked as the app in front |

- The Siri app that the owner opened from the Home Screen was `com.apple.campo`. The black screen came from **opening a different app** and is not a capture problem. We do not know why `com.apple.siri` is empty.
- In `com.apple.campo`, pressing the new conversation button put the cursor in the input field and showed the English keyboard. We entered "1 더하기 2는?" with keys and pressed the send button, and the answer was "그 결과는 3입니다." ("The result is 3."). The first capture, about 4 seconds after sending, already showed the answer. Tested once.
- The text went in as `1 더하기2는?`, **without the second space.** The command ended as a success. We do not know the cause.
- Sending the Siri button signal opened voice Siri. In that state it did not take text entered with keys. Double-tapping the bottom of the screen or tapping the open Siri did not bring up a text field. We did not check whether the "Type to Siri" setting was on.
- Neither app was in the list of installed apps.
- Sending the home button signal went to the Home Screen.

## Restart

The owner restarted the iPhone with Wi-Fi on and no cable. It waited on the lock screen for about 3 minutes before being unlocked. The connection state was recorded every 2 to 10 seconds.

| Time | State |
| --- | --- |
| 11:51:34 | Tailscale dropped |
| 11:54:33 | Tailscale and the connection port came back together. They had been gone for the roughly 3 minutes in between |
| 11:54:41 | The developer image was missing. It did not come back by itself |

- We did not record exactly when it was unlocked. Going by how long we waited, **we assume that they came back after the first unlock.** Design for the case that a restarted iPhone cannot be used remotely until a person unlocks it.
- The pairing made earlier still worked.

### Mounting the developer image again

| Condition | What the iPhone did |
| --- | --- |
| A request on a new connection while one connection to the image service was left open | Neither an answer nor an error. Restore code identical to the committed code hung for more than 3 minutes, with no connection to Apple's server during that time |
| The same request on a new connection after closing the earlier one | Answered in 0.2 seconds |
| Asking for the signature fetched for this iPhone earlier | It was still there after the restart. No request to Apple's server was needed |
| Mounting the image while the screen was locked | Refused with `DeviceLocked`. The iPhone had already been unlocked once since the restart |
| Mounting the image while unlocked | **Mounted in 71 seconds** over Wi-Fi and Tailscale, without a cable. The capture right after it was normal too. Tested once |

The build that succeeded was a test build changed to close the earlier connection. The committed `ohand` still has the hang.

### Restart with Developer Mode off

The same day, the same iPhone was restarted without a cable and with Developer Mode off. The owner put the restart at around 13:29. The moments it dropped and came back were not recorded.

**Confirmed**

| Time | State |
| --- | --- |
| Around 13:11, before the restart | Developer Mode off, image present |
| 13:39 to 13:44 | Developer Mode off, unlocked, no image. It did not come back by itself |
| 13:44 | Tried to mount it with the signature left on the iPhone. The transfer finished, and the mount step refused it with `ImageMountFailed` |
| 13:49 | Asking for the saved signature returned `InternalError` and `Failed to find a cached manifest`. No image was sent |
| 13:50 | Tried to mount it with a new signature from Apple. The same step refused it with `ImageMountFailed`, and the detailed message was `Developer mode is not enabled.` |

- If Developer Mode is off after a restart, the image cannot be mounted. Capture and input need the image, so they cannot be used.
- The Mac's log had no line of an Apple tool handling the image after 10:38.
- We did not read the detailed message at 13:44.

**Assumed**

- iOS deleted the saved signature when it refused at 13:44. Nothing else was done on this iPhone in between.
- iOS checks Developer Mode only when mounting an image, and leaves an image that is already mounted when the mode is turned off. That would explain the results at both 13:11 and 13:50.

**Not known**

- Whether there was a restart between mounting the image and 13:11. The owner said there was, but there is no record. If there was, the explanation above does not hold.

## Web Inspector service

- On 2026-12-24, with iOS 27.2.1, the check-in to `com.apple.webinspector.shim.remote` succeeded over Tailscale in about 0.4 seconds. Nothing was sent after it, and no page was read.

## Pictures in Safari

On 2026-12-26 we checked one static page with six images in Safari on an iPhone 13 Pro Max. Four images had their own element with type `unknown` and bit 2 in `raw.bits`.

- With no `alt` attribute, the name was an empty string. The checker asked a person to confirm `picture_without_name`.
- With descriptive `alt`, a file name as `alt`, or an `aria-label`, the element had a name. The checker raised no finding for these three.
- With `alt=""`, both with and without `role="img"`, we found the row label but could not match a separate image element. There was no picture name to judge in either row.

Other apps were not tested.

## Opening a web page

On a real iPhone, `com.apple.coredevice.feature.launchapplication` opened a page in Safari when `options` had a
`payloadURL`. Three forms were tried:

| `payloadURL` | Answer | Page |
| --- | --- | --- |
| dictionary `{"relative": "<address>"}` | accepted | loaded |
| string `"<address>"` | refused with CoreDevice error 4864, a dictionary is required | no |
| in `platformSpecificOptions` instead | accepted | nothing arrived |

So an accepted request does not mean that the page is open. Only the server of the page can tell. Safari asked nothing
first, and showed "Not Secure" for plain HTTP.

## A link in a named app

On 2026-12-26, with an iPhone 13 Pro Max on iOS 27.2.1 over Tailscale, apps were opened with and without a `payloadURL`.

| What was sent | Time | What happened |
| --- | --- | --- |
| Calculator, already running, no link | 0.9 to 1.6 seconds, 10 times | in front |
| Calculator, already running, with a link | 0.9 to 1.6 seconds, 10 times | in front |
| Calculator after quitting it, no link | 1.3 to 2.2 seconds, 10 times | in front |
| Calculator after quitting it, with a link | 1.2 to 1.4 seconds, 10 times | in front |
| A search link for Maps, in Maps | 1.7 to 2.2 seconds, 3 times | the word was on the screen in the next reading, 3 of 3 |
| A link with a scheme that no app has | | accepted without an error, and the named app came to the front |
| A link with the scheme of another app | | accepted without an error, and the named app came to the front, not the other one |

- **A link is not faster than opening the app**, so opening an app stays as it was. The differences in the table come from the
  order of the tries.
- iOS asked nothing first, and the list of apps was not needed.
- An icon on the Home Screen was not timed.

## Names of apps

On an iPhone in Korean, read once:

- The list of apps had the names of Apple's apps in English, such as `Clock` and `Weather`.
- The layout of the Home Screen could be read too, with a `displayName` next to the bundle ID of each app. It had every app
  that was installed from elsewhere, also those in folders, and **none of Apple's**. It was not checked whether those were
  on the Home Screen at all.
- Most names there were the same as in the list. A few were in Korean there and not in the list.

## The timer in Clock

- The wheels for hours, minutes and seconds were three elements of an unknown type, without a name and without a value.
- The title and the tab are both called "타이머". With `--type button`, only the tab fits.

## Not tested

- The exact moment the connection comes back around the first unlock
- Fetching a new signature from Apple's server and mounting without a cable, with Developer Mode on and no saved signature. The signature itself was fetched without a cable
- A restart where there is only cellular
- Moving a slider in a language that is written from right to left. `ohand` takes the left end for 0 percent, which may be wrong there
