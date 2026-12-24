# Device control specification

This document sets out, from the user's point of view, how `ohand` handles an iPhone. It says only what has to work, not how to build it. Whoever implements it works from this document alone and does not open the original repository.

## How to read this

These marks show where each statement comes from.

| Mark | Meaning |
|---|---|
| [doc] | Behavior from the public documentation of the reference tool, in our own words |
| [issue] | Drawn from symptoms that users described in public issues |
| [decided] | Already decided for orchardhand. It wins over the other marks |
| [proposed] | Added while writing this specification. It can change before implementation |
| [open] | Cannot be settled from the documentation alone. Collected under [Open questions](#open-questions) |

The names of commands, options and result fields are not set here. Whoever implements this chooses new ones that fit `ohand`.

## Scope

- Device: a real iPhone with iOS 27 or later. [decided]
- Controlling side: macOS, Linux, Windows. [decided]
- Connection: over Tailscale only. USB or the same router is not offered as an everyday path. [decided]
- No extra app is installed on the phone. [doc]
- Simulators and Android are not covered. [doc]
- iPad is [open]. The documentation is about iPhone, and one issue says that some of it worked on an iPad.

## Rules for every feature

### A result is one of three [decided]

| Result | Meaning | What to do next |
|---|---|---|
| Sent | The whole input went out | Check the screen and decide the next action |
| Not sent | No input went out at all | Fix the cause, then it is fine to try again |
| Unknown | At least part of it may have reached the phone | **Do not press again.** Read the screen first |

- Features without input, such as reading the screen or listing apps, do not use these three and answer success, failure or pending. [proposed]
- **"Sent" does not mean "the app reacted".** The phone does not say that it received a touch. [doc] So the result carries these separately:
  - whether the screen was read again after the input
  - whether the screen changed: changed, same, could not compare
  - whether the app in front changed
- `ohand` never sends an unknown action again by itself. A batch also ends right there. [decided]
- If the caller cut `ohand` off by a timeout and got no result, treat it as unknown. [doc]

### Check the app in front before pressing [decided]

- Every input that reaches an app, such as a tap, scroll, pinch or typing, checks the app in front right before it is sent.
- If it is not the expected app, nothing is sent and the result is not sent. The answer names both the expected app and the app actually in front.
- Nothing is sent either when the app in front cannot be determined. [proposed]
- What sets the expected app is [open].

### Requests that were cut off do not run later

- If the caller is gone, input waiting for its turn is dropped, and an action in progress finishes only up to lifting the finger and then stops. [doc]
- A request that was cut off must not run minutes later and move the screen. [issue 27]

### Money, messages, orders

- `ohand` does not filter dangerous buttons. It carries out a payment or a transfer when told to, so the caller has to judge before asking. [doc]
- When identity has to be confirmed (Face ID, passcode), it waits until the user has done it. [doc]

### Output

- The default output is a structured format for programs, and a format for people can be chosen. [doc]
- The exit code alone tells apart success, not sent or failed, unknown, and pending. [doc]
- A failure contains a code for the cause, a plain explanation and what to do next. [doc]
- With several phones and none chosen, it does not pick one but fails with a list. [doc]

### Common acceptance criteria

- [ ] After an unknown, no new input goes to the phone.
- [ ] Asking for input while another app is in front leaves the screen as it is, and the result is not sent.
- [ ] Cutting the connection while input is being sent gives unknown, not sent.
- [ ] When the requester of a waiting input is cut off, that input does not run even if the connection is alive.
- [ ] No input goes to a locked phone, and it says "locked" only when it has confirmed the lock.

## 1. Reading the screen as text

**Purpose.** Know what is on screen without looking at a picture, and choose what to press next.

**Input.** None. Options: include elements off screen, only the app in front, details including identifiers. [doc]

**Expected result**
- Returns the app in front, the screen size and a list of elements. [doc]
- For each element: name, value, kind, position and size, whether it can be pressed, and a mark to refer to it again on this screen. [doc]
- By default only elements visible on screen. Web content inside apps is included. [doc]
- Also gives the app's unique name, which can be used to open it again. If it cannot be found out, it says so and does not fill in an empty value. [doc] [issue 17]
- It is clear when the screen was read. [doc]

**On failure**
- If the phone answers late, it says pending and does not make up an empty screen. The caller can go on waiting for the same request. [doc]
- If there is already a newer screen than the one waited for, the result is marked as outdated. [doc]
- It does not conclude that the phone is locked or stuck only because there is no answer. [doc]
- If there is nothing but the app itself, it reads a little longer, and if there is still nothing it adds a warning. [doc]

**Acceptance criteria**
- [ ] The names of the visible items on the first screen of Settings are in the list, and switches have an on or off value.
- [ ] Items off screen are not in the default result and appear when asked for.
- [ ] When the answer is late it ends as pending, and waiting on gives the screen of the same request.
- [ ] A pending result is never used as if there were a screen, so that input goes out.

**Limits.** Notification banners and system popups may not be in the list. [doc] There was a case where the list and the real screen did not match on a screen built with web content. [issue 31]

## 2. Choosing an element

**Purpose.** Point at a target by the words on screen instead of coordinates.

**Input.** One or more of these conditions. [doc]
- Name: exactly, contains, regular expression
- Value: exactly, contains, regular expression
- Kind: button, switch, input field, text, image, link and so on
- Identifier, or the mark of an element on the screen just read
- Narrowing down to the inside of another element
- Which one, when there are several

**Expected result**
- Returns the matching elements and their number. [doc]
- With only a name, it looks for exactly that name. Items whose name and value are joined on one line are also found by the name alone. [doc]
- When choosing something to press, a button and its text in the same place count as one. [doc]

**On failure**
- If there is none, the result is not sent, together with a short list of what is on screen now. [doc]
- If there are two or more, it does not choose but answers not sent and shows the candidates in order. [doc]

**Acceptance criteria**
- [ ] With two buttons of the same name, nothing is pressed and two candidates are shown.
- [ ] Choosing the Nth of the candidates always selects that element, also when overlapping texts and buttons are mixed. [issue 27]
- [ ] Using a mark of an earlier screen on a new screen presses no other element and ends as not sent. [proposed]

## 3. Tap

**Purpose.** Press a button or item as with a finger.

**Input.** Conditions for an element, or a point on screen. Options: long press (with a duration), double tap, not waiting for the screen to settle. [doc]

**Expected result**
- Presses the middle of the element once. [doc]
- After pressing, it waits within a set time for the new screen to settle and returns the elements of the new screen too. So there is no need to read again right away. [doc]
- If the screen never settled, it says so. [issue 27]
- If asked not to wait, it checks only once and briefly. This is for places where the screen hardly changes, such as a keypad. [doc]

**On failure**
- If something else covers the target, it does not press. The result is not sent. [doc]
- If the screen is the same, it says so. It does not press again. [doc]
- If another app appears after pressing, it says so. [doc]

**Acceptance criteria**
- [ ] Pressing an item in Settings by name gives a result with the elements of the next screen.
- [ ] Pressing where nothing reacts gives sent, with the screen unchanged.
- [ ] On a screen where the app does not react to presses, it does not say that the screen changed without a visible change. If it cannot be sure, it answers that it could not compare. [issue 31]
- [ ] A tap asked for once never goes out twice, whatever fails.

## 4. Scroll

**Purpose.** Move through a list, or scroll down until the wanted item is visible.

**Input.** Direction (up, down). Options: an element to look for and the maximum number of times. [doc]

**Expected result**
- Without an element to look for, it moves one step. [doc]
- With one, it moves until the element is visible and returns the element and the number of moves. [doc]
- If it is visible from the start, it does not move. [proposed]

**On failure**
- If it is not found after the maximum number or at the end of the list, it answers "sent but not found". This is not "not sent", because the screen has already moved. [doc]
- If a result is uncertain on the way, it stops as unknown. [decided]

**Acceptance criteria**
- [ ] Finds an item far down a long list by name and brings it on screen.
- [ ] Looking for an item that does not exist ends within the set number and says that it was not found.
- [ ] Ends within the set time limit even in an app whose screen keeps changing. [issue 27]
- [ ] On a screen with two columns, the shorter side bouncing back is not taken for broken input. [issue 17]

**Not in the documentation.** Nothing describes repeating a horizontal scroll until a wanted element appears. The documentation has a separate action that swipes the screen once with a direction and coordinates. Whether to include it as part of scrolling in this scope is [open].

## 5. Pinch

**Purpose.** Enlarge, shrink and rotate a map or photo with two fingers.

**Input.** Spread or pinch, scale, angle and direction of rotation, an element or point as the center, duration. Scale and angle can be given together. [doc]

**Expected result**
- Without a center, it uses the middle of the screen. [doc]
- Reports "sent" and "the screen changed" separately. On a screen that cannot zoom, no change is not an error. [doc]

**On failure**
- If the center is too close to the edge for two fingers, the result is not sent. [doc]
- A scale outside the allowed range is not sent. The range is [open].

**Acceptance criteria**
- [ ] On a map, spreading zooms in and pinching zooms out.
- [ ] With an angle, the map turns in the same direction.
- [ ] With a corner of the screen as the center, no input goes out.

**Limits.** If a finger lands on an item that can be pressed, that item may open. [doc]

## 6. Text input

**Purpose.** Put text into an input field. If needed, clear it first or press Return afterwards.

**Input.** The text. Options: clear first, press Return at the end. [doc]

**Expected result**
- Korean is entered by pressing 2-set keys one at a time. Pasting shows a prompt asking for permission, so it is not the default way to enter Korean. [decided]
- While entering text with keys, the user's clipboard is neither read nor changed. [proposed]
- Returns both the value before the input and the value before Return. An empty value and a value that could not be read are told apart. [doc]
- Apps may format, hide or correct text, so a difference from the requested text alone is not judged a failure. The actual value is shown. [doc]

**On failure**
- If there is no input field to take the text, the result is not sent. [doc]
- If it is cut off after a few characters, the result is unknown. It does not start again from the beginning. [decided]
- If the value is unchanged, empty or could not be read, a warning is added. In that case Return is not pressed. The letter keys have already gone out, so a request that included Return ends as unknown. [doc]
- If only clearing was asked for, an empty value is normal. Return is pressed only when the field was confirmed to be empty. [doc]
- If the text contains characters that cannot be entered, it does not enter a part but answers not sent from the start. [proposed]

**Acceptance criteria**
- [ ] A Korean sentence with finals, double finals, double consonants and compound vowels put into Notes appears exactly as given.
- [ ] Text mixing Korean, English, digits and punctuation goes in in order.
- [ ] No paste permission prompt appears while entering Korean.
- [ ] If the app does not take the text and the field is empty, it does not answer success without a warning. [issue 5]
- [ ] If it cannot confirm that the text went in, Return does not go out.

**To be settled.** The state of the phone's keyboard language and the input of emoji and Chinese characters are [open]. The documented tool enters text by pasting, so there is no evidence about key input.

## 7. Capture and recording

### Capture

**Purpose.** See as a picture what text cannot tell (photos, colors, layout).

**Input.** The file to save to. [doc]

**Expected result.** Saves the screen in use as a PNG and returns where the file is. A screen shown in landscape gives a landscape picture. [doc]

**On failure.** If no picture is received, it answers failure and leaves no empty or broken file. [proposed] The documentation does not describe capture failures.

**Acceptance criteria**
- [ ] The saved PNG matches the phone's screen and opens normally.
- [ ] Capturing works even while reading the screen is pending. [doc]

### Recording

**Purpose.** Keep a video as evidence while doing several actions.

**Input.** Start, stop, show the state. The file to save to is set at the start. [doc]

**Expected result**
- Reading, tapping and scrolling work during the recording. [doc]
- Stopping returns the location, length, screen size and any damage of the MP4 file. [doc]
- Even if the screen stands still, the length of the video equals the real recording time. [doc]
- There is a maximum length. Beyond it, the recording ends by itself and completes the file up to then. [doc] The value is [open].

**On failure**
- If a recording is already running, it does not start a new one, and if there is none to stop, it says so. Neither changes the existing state. [doc]
- If part of the video was lost in transfer, it says with a warning from when it is damaged. [doc]
- If the connection drops, it completes the file up to then and gives the reason it ended the next time it is asked. [doc]

**Acceptance criteria**
- [ ] A file finished after tapping and scrolling during the recording opens in common players and shows those actions.
- [ ] A second start does not ruin the first recording.
- [ ] A damaged video is not reported as normal without a warning.

**Limits.** The documentation has no sound recording. During a recording, the phone's user sees a sign that the screen is being shared. [doc] Some apps hide content or warn at that time. [doc]

## 8. Opening apps

**Purpose.** Bring the needed app to the front. To begin at its first screen, quit it and open it again.

**Input.** The app's unique name or visible name. Options: start fresh, launch arguments and environment variables to pass to the app. [doc]

**Expected result**
- Answers after checking that the app is in front. [doc]
- With launch arguments or environment variables, it starts the app fresh and says so. Values of environment variables are not repeated in the result. [doc]
- The names and unique names of installed apps can be listed. [doc]

**On failure**
- If it does not come down to exactly one installed app, nothing is opened. [proposed]
- If the app was asked to open but does not come to the front, it does not answer success but names the app in front now. [proposed]
- If the phone is locked, it asks the user to unlock it. [doc]

**Acceptance criteria**
- [ ] Opening Settings by its unique name brings Settings to the front.
- [ ] Choosing to start fresh reopens an app that was on a deep screen.
- [ ] A secret passed as an environment variable stays out of the result and the log.

**Limits.** Names in the app list may be in another language than on the phone, so the unique name is certain. [doc] Installing and deleting apps, and only quitting an app, are not in the documentation.

## 9. Scripts and batches

**Purpose.** Run several actions in one request, and give frequent flows a name to use them again.

### Batch

**Input.** A list of actions in order. It can hold opening an app, waiting, tapping, typing, scrolling, pinching, reading a value, reading a list and checking that something is there. Each action can have a condition and a message for when it stops. [doc]

### Script

**Input.** JavaScript from a file or standard input, or the name of a saved script. Named arguments can be passed. [doc] Loops, conditions and variables can be used.

**Expected result**
- The features in this document can be called inside a script and give the same results as when called separately. [doc]
- It can wait, with a limit, until an element appears. [doc]
- It can collect rows while scrolling a list. The same row appears only once, and section titles such as dates can be attached to the rows below them. [doc]
- Returns the returned value, the log and the number of inputs sent. [doc]
- The list and descriptions of saved scripts can be viewed. [doc]

**On failure** (both)
- It stops at the first failure and says at which action and why it stopped, the screen at that time and the number of inputs sent until then. [doc]
- If it stopped after at least one input went out, the whole result is unknown. If none went out, it is not sent. [doc]
- A script can catch an expected failure and go on. An unknown can be caught, but nothing more can follow. [doc]
- If an app other than the opened one comes to the front, no input is sent and it stops. [doc] [decided]
- Running time and memory are limited, and it stops beyond the limit. [doc]
- A recording started by a script ends with the script. [doc]

**Safety.** A script can only control the phone and calculate. It cannot open files on the computer, access the internet or run programs. [doc] Personal information read from the screen is not saved in script files. [doc]

**Acceptance criteria**
- [ ] Opening Notes, writing in a new note, reading that text back and returning it finishes in one request.
- [ ] If the third action presses an element that is not there, the fourth action does not run.
- [ ] A script that catches an unknown to go on cannot send any more input either.
- [ ] Collects a list over several screens without gaps or duplicates.
- [ ] A script that never ends stops at the time limit.

## 10. Diagnosis and first setup

**Purpose.** Know what is not ready, and follow what to do on the phone one step at a time.

**Input.** Only check, set up with guidance, make a file for reporting a problem. The touch test can be skipped. [doc]

**Expected result.** Each item is one of pass, fail, cannot tell or skipped, and each failed item comes with a short way to fix it. [doc]

| Item | What to check | Source |
|---|---|---|
| iOS version | Whether it is 27 or later | [decided] |
| Tailscale | Whether the phone can be reached over Tailscale | [decided] |
| Pairing | Whether the phone trusts this computer | [doc] |
| Developer Mode | Whether it is on. The user turns it on and restarts | [doc] |
| Developer disk image | Whether the components needed for reading the screen and input are on the phone. If not, try to install them | [doc] |
| Lock | Whether it is unlocked | [doc] |
| Reading the screen | Whether it brings Settings to the front and reads real elements | [doc] |
| Touch | Whether it really reaches the phone, by moving the Settings list and moving it back | [doc] |
| Auto-Lock | Recommend turning it off for long use. Not required | [doc] |

**On failure**
- "The check has finished" and "ready" are told apart. If a required item was skipped, it does not say ready. [doc]
- An item that cannot be checked over the current connection is shown as could not check, with the reason, not as a failure. [doc]
- A check that is impossible because an earlier item failed is left as skipped, without making up a new cause. [proposed]
- The phone's settings are changed only when the user clearly asked for it. [doc]

**File for reports**
- It can be made even if no phone is found. [doc]
- Device identifiers and network addresses are hidden by default, and the same value is replaced by the same alias. Tailscale addresses and device names are hidden too. [doc] [proposed]
- Pairing secrets are not included. [doc]
- It tells the user to check it before sharing, because screen contents or names may remain. [doc]
- If given a command to run with it, it runs the command only once. [doc]

**Acceptance criteria**
- [ ] A phone with Developer Mode off shows as not ready, with how to turn it on. If the connection does not allow checking, it shows as could not check.
- [ ] After the touch test, the Settings list is back where it was.
- [ ] If the touch test is skipped, it does not answer ready.
- [ ] Searching the report file for the real device identifier and Tailscale address finds nothing.

## 11. Wireless connection

**Purpose.** Control my phone without a cable and from another place.

**Input.** The Tailscale address or name of the phone. Once registered, it is not asked again. Registering the address is [doc], limiting it to Tailscale is [decided].

**Expected result**
- Connects over Tailscale only. It does not quietly switch to another path even if there is one. [decided]
- When registering, it saves the address only after checking that the phone there is the chosen phone. [doc]
- When the phone changes from Wi-Fi to cellular, a connection opened earlier stays and the next action can go on. [decided]
- "Registered" and "ready for reading and input" are reported separately. [doc]

**On failure**
- If it is a different phone or there is no answer, the new address is not saved and the earlier registration stays as it is. [doc]
- If it drops during input, the result is unknown. After reconnecting, that input is not sent again. [decided]
- If a new connection cannot be opened on cellular, it explains the cause and what to do, such as connecting the phone to Wi-Fi or a hotspot. [proposed]

**Acceptance criteria**
- [ ] Reading and tapping work over Tailscale even when the computer and the phone are on different networks.
- [ ] With Tailscale off, it does not connect even on the same router.
- [ ] After opening a connection on Wi-Fi and turning Wi-Fi off to change to cellular, reading and tapping work without reconnecting.
- [ ] Registering the address of another phone is refused and the earlier registration remains.
- [ ] The same tests pass on macOS, Linux and Windows.

Opening a **new** connection with only cellular on is not in these criteria. The documentation says that the phone refused in that state.

## Problems to solve

Limits written in the public documentation and issues that we have to solve or avoid.

| Problem | What is known | Our goal |
|---|---|---|
| Linux | Out of scope in the documentation. Issue 17 reports that some of it worked | Pass the same criteria as macOS and Windows |
| First registration over Tailscale | According to the documentation, another path (USB or home Wi-Fi) also has to be open for the first registration. In issue 17 it was blocked even then | Settle the first pairing procedure and verify it on a new device |
| Cellular | New connections over cellular alone are refused | First guarantee that a connection opened earlier stays |
| False success of taps | In a certain app, it reported a change although the screen was the same (issue 31) | Report could not compare when not sure |
| Blocked pasting | Looks like success although no text went in (issue 5) | Korean through keys, check the value |
| Loss of the clipboard | Formatted content copied in an app cannot be restored | Key input does not touch the clipboard |
| Notification banners and popups | Not in the list, and they catch taps near the top | Report changes of the app in front. How to know about banners in advance is open |
| Screens that keep moving | Reading and scrolling take long (issue 27) | Keep the time limit and say that it did not settle |
| Speed of reading | Measurements in the documentation are over 1 second each, and a tap takes a few seconds including the check | Measure over Tailscale ourselves and set a goal |
| Reading the screen stalls | Sometimes there is no answer and it needs recovery. Control Center cannot be read during a recording | Recover only the reading, without sending input again |
| Damage in wireless recordings | A loss over wireless can break the rest of the video, so the documentation recommends USB | We do without USB, so reporting damage is a must. The quality goal is open |
| Automatic installation of components | Not verified whether it really installs on a new phone | Verify with a phone that does not have them |
| Gaps in remote checks | Developer Mode cannot be checked directly over a remote connection | Show could not check and make up for it with other checks |
| Wrong verdict of the touch check | Judged normal input as a failure on a two-column screen (issue 17) | Judge on a list that really moves |
| Landscape | On ordinary iPhones that do not fold, landscape is out of scope | Decide whether to support it |
| Folding phones | While folding or turning, it may be unclear which screen it is. Upside down is not verified | Not sent if the screen is not certain |
| Differences between iOS versions | Outside 27.0.1 to 27.2.1, the items read may mean something else | A reading test for every new version |
| Windows 10 | Listed as supported, but only Windows 11 was checked with a real device | Decide which Windows versions to support |

## Open questions

1. **First pairing.** The decision to connect over Tailscale only conflicts with the documentation, which says that USB or the same Wi-Fi is needed the first time. We have to decide whether the first setup is an exception.
2. **How long cellular lasts.** There is no evidence for how long and in which cases it stays. This includes locking the phone, airplane mode, the computer sleeping and Tailscale reconnecting.
3. **State of the keyboard.** How to check and change whether the phone is on 2-set Korean, and the effect of auto-correction and auto-capitalization, have to be checked on a real iPhone.
4. **Characters without keys.** We have to decide whether to refuse emoji, Chinese characters and other languages, or to paste them only when the user chooses to.
5. **What the expected app is.** We have to decide whether the app has to be named every time, or whether the last opened app or the app of the last screen read counts. This includes the Home Screen and system windows.
6. **Apps that do not react to input.** The cause of issue 31 was not found. We do not know whether the app blocks it or the screen that was read is wrong.
7. **Numbers.** Waiting times, number of scrolls, range of scale, recording length and script limits are measured in our environment and then set.
8. **Overlapping requests.** We have to decide whether to queue or refuse them, and whether one can ask about an action in progress.
9. **Failures of capture and opening apps.** The documentation hardly describes them. Most of what this document says about them is proposed.
10. **iPad, landscape, folding phones.** We have to decide whether the first version includes them.
11. **What the phone needs.** The checklist in section 10 follows the reference tool. The items needed may differ depending on the method we choose.

## Features left out of this specification

These are in the public documentation but were not in the requested scope, so they are not described in detail: a single swipe, single key input, the home, lock and volume buttons, turning Do Not Disturb on and off, collecting the phone's logs, and an MCP server for agents.
