# DroidPod feature comparison

Based on the README, `docs/tools.md` and `docs/security.md` of [HyunSeob/droidpod](https://github.com/HyunSeob/droidpod) (2026-12-23, `34b66fc`).
This is research for planning. **Most of the features here are not implemented yet.** [feasibility.md](feasibility.md) says what exists now.

## The two methods compared

- **A. Native:** the computer uses the developer services built into iOS 27 (CoreDevice). Nothing is installed on the iPhone and nothing is signed. A tunnel between the computer and the iPhone has to stay open.
- **B. Runner:** a signed WebDriverAgent is installed on the iPhone and called over HTTP. With a free Apple ID it has to be signed again every 7 days.

Both need Developer Mode on and the developer disk image (DDI) mounted. The DDI is gone after a restart. When this was written, the automatic restore of `ohand` still [hung after a restart](observations.md#restart). It was fixed later and [has worked once](spec/sources-control.md).

## Verdicts

- **Possible:** there is an API or code to use.
- **Different:** the result is similar, but the behavior or conditions differ from DroidPod.
- **Impossible:** iOS has no way to do it.
- **Not confirmed:** there seems to be a way, but not enough evidence.

The verdicts come from documents and source code. Only capture, tapping, opening apps, locking and pasting with A were confirmed on a real iPhone. B was not confirmed on a real iPhone.

## Conclusion

1. **Both A and B can do most of what concerns the screen.** B is better at reading and writing text. A is better at the app list, multi-touch, the clipboard and screen video, and B alone cannot get the app list.
2. **For security features, A and B hardly differ.** OAuth, pairing codes, permissions, Pause, Revoke All and app blocking are handled by a gateway in front, not on the iPhone.
3. **Four things cannot be carried over as they are.** Receiving every notification without missing any, replying to a notification without opening the app, controlling behind a black screen, and stopping by pressing a volume key twice.
4. **A is the default, and the computer keeps the connection open.** New connections are refused on cellular, but one opened earlier on Wi-Fi continued on 5G. The weakness is that a connection lost away from home cannot be opened again until the iPhone is back on Wi-Fi. If that becomes a problem, add B, which is a server of its own. Whether B works on cellular is not confirmed.

## Tools

| DroidPod tool | A | B | Evidence and differences |
| --- | --- | --- | --- |
| `phone_status` | Possible | Possible | A: the list of services in the tunnel. B: `/status`, `/wda/locked`, `/wda/activeAppInfo` |
| `phone_get_tree` | Different | Possible | A: go-ios has code that reads elements one at a time through `axAuditDaemon`, and the mobilerun documentation says its native method supports the accessibility tree. idevice does not have it yet. B: `/source` |
| `phone_screenshot` | Possible | Possible | A: `screencaptureservice`. B: `/screenshot`. Grid, zoom and crop are done in the gateway |
| `phone_wait` | Different | Possible | Reads the screen repeatedly. For A it depends on reading the tree |
| `phone_click` | Possible | Possible | A: only points directly. Tapping by name needs the tree. B: both points and elements |
| `phone_type` | Possible | Possible | A: entering Korean and English by pressing keys in keyboard order was confirmed on a real iPhone. The current keyboard has to be known, and emoji do not work. Pasting shows a permission prompt every time. B: `/wda/keys` |
| `phone_key` | Possible | Different | A: all USB keyboard keys. B: hardware buttons and some special keys |
| `phone_scroll`, `phone_drag` | Possible | Possible | A: dragging a touch. B: W3C actions |
| `phone_pinch` | Possible | Possible | A: touch reports with up to five fingers. B: W3C actions |
| `phone_read_list` | Different | Possible | Scrolls, reads and merges. Done in the gateway |
| `phone_global_action` home, lock, wake | Possible | Different | A: home and power buttons. B: `/wda/homescreen`, `/wda/lock`. There is a bug report that B's lock opens Siri on iOS 27 instead of locking the screen ([WDA #1301](https://github.com/appium/WebDriverAgent/issues/1301)). The pull request that fixes it is not merged, and the version we use (v16.15.3) still has the bug |
| `phone_global_action` back | Different | Different | iOS has no common back button. Swipe from the left edge or press the back button on screen. This does not work in every app |
| `phone_global_action` app switcher, notifications, Control Center | Not confirmed | Not confirmed | Needs swipes from the edge. SideTap says that B's touches do not reach the area of the home indicator |
| `phone_clipboard` | Possible | Different | A: reading and writing through `pasteboardservice`. B: there is `/wda/getPasteboard`, but iOS lets only the app in front read it |
| `phone_list_apps` | Possible | Impossible | A: the app list service. B: no public API gives the list of other apps, so it needs A's tunnel |
| `phone_open_app` | Possible | Possible | A: `appservice`. B: `/wda/apps/launch` |
| `phone_open_url` | Different | Possible | A: the app to open has to be named. mobilerun's native method does not support links without an app yet. B: `/url` |
| `phone_files` | Different | Different | Only the photo folder and the documents of apps with file sharing turned on can be moved through the tunnel. Something like DroidPod's shared box needs an app of its own |
| `phone_notifications` | Not confirmed | Not confirmed | See [Notifications](#notifications) |
| `phone_notification_action` | Not confirmed | Not confirmed | See [Notifications](#notifications) |
| `phone_reply_notification` | Not confirmed | Not confirmed | See [Notifications](#notifications) |
| `phone_request_control`, Take Control | Possible | Possible | A web page of the gateway. A: HEVC video. B: MJPEG video. This project has implemented neither |
| `phone_release`, one client at a time | Possible | Possible | Handled in the gateway |
| Scripts such as `phone_script` | Possible | Possible | Handled in the gateway |
| `phone_update` | Possible | Different | A: only the program on the computer is updated. B: the runner has to be signed and installed again |

## Security and connection

| DroidPod feature | Verdict | Where and how |
| --- | --- | --- |
| MCP (Streamable HTTP), works with several agents | Possible | Gateway. Has nothing to do with the iPhone |
| OAuth 2.0 + PKCE S256, Device Flow, dynamic registration | Possible | Gateway |
| 6-digit pairing code and a limit on attempts | Different | The code is shown on the computer's screen, not the iPhone's. The advantage is that an agent cannot read it from the iPhone's screen. But an agent on the same computer can read it in the terminal, so that has to be prevented separately |
| `phone:read` and `phone:control` permissions | Possible | Gateway |
| Pause | Possible | The gateway refuses every call. It is saved so that it survives a restart |
| Revoke All | Possible | Deletes all tokens and registrations of the gateway. Removing the iPhone's pairing with the computer is separate |
| Tailnet Only | Possible | Open the gateway only on the Tailscale address, or use `tailscale serve` |
| Public Funnel | Different | Opened on the computer, not the iPhone. See [Funnel](#where-to-open-funnel) |
| Blocking sensitive apps | Different | Check the app in front right before input and capture, and block it. B can tell through `/wda/activeAppInfo`, and with A we could read the app in front from the list of running apps. Whether it can tell screens on top, such as Control Center, is not confirmed. The app can change between the check and the action. Like DroidPod, it cannot tell sites inside a browser apart |
| Hiding notifications of protected apps | Different | Banners at the top of the screen are in the image as they are. The sure way is that the owner turns off previews for those apps in the iOS settings |
| Recent activity log | Possible | Gateway |
| Stopping at once on the device | Different | See [Stopping at once](#stopping-at-once-on-the-device) |
| Black screen | Impossible | See [Covering the screen](#covering-the-screen) |
| Keeping the screen on while controlling | Different | Set Auto-Lock to Never. Whether control delays Auto-Lock is not confirmed |
| Unlocking, confirming payments | Impossible | Neither method does it for you. A person does it |
| Working with just the phone, without a computer | Not confirmed | See [Stage 2](#stage-2-moving-into-an-iphone-app) |

## Points checked in detail

### Notifications

iOS has no public API that lets an app read or reply to notifications of other apps. Nothing corresponds to Android's notification access permission, so DroidPod's method cannot be carried over. Three ways remain.

| Method | Reading | Pressing buttons | Replying | Limits |
| --- | --- | --- | --- | --- |
| Open the Notification Center screen (A, B) | Not confirmed | Not confirmed | Not confirmed | First check whether Notification Center can be opened by swiping down from the top. Even then the iPhone has to be unlocked and the screen is in use. Notifications without previews and ones already cleared cannot be read. Replies are written into the field that appears after a long press on the notification |
| Bluetooth ANCS (independent of A and B) | Possible | Different | Impossible | The computer has to be paired with the iPhone over Bluetooth and be near it. It receives titles and texts in real time. There are only two buttons, positive and negative, and no text can be sent. Apple does not guarantee that the service is always there |
| Notification automation in Shortcuts (independent of A and B) | Not confirmed | Impossible | Impossible | A shortcut runs when a chosen app gets a notification and sends it to the computer with a URL request action. It does not need the DDI |

ANCS is a [specification](https://developer.apple.com/library/archive/documentation/CoreBluetooth/Reference/AppleNotificationCenterServiceSpecification/Specification/Specification.html) published by Apple. The document is old, and we could not confirm whether it still holds on iOS 27 or whether it works with Bluetooth on all three operating systems.

The Shortcuts automation is only a candidate and was not tested. [Apple](https://support.apple.com/en-us/149045) introduced it as a new automation in iOS 27. That it filters titles and contents and passes them to the shortcut is known only from a [report](https://appdook.com/news/ios-27-shortcuts-new-actions). Whether it has to be set up for each app and whether it runs without asking is not confirmed. There is also a [developer forum post](https://developer.apple.com/forums/thread/852334) saying that it does not run for some notifications, but we could not open the original.

**Recommendation:** if Notification Center can be opened, build reading and replying on that screen first. Add ANCS if real-time notifications without gaps are really needed. Replies use the screen either way, so they cannot be sent without taking over the screen as in DroidPod.

### Calling from Siri

With `@AppIntent(.tool)` in iOS 27.3, Siri is said to be able to call features of an orchardhand app. This is not confirmed. The direction is from Siri to us, and it is not a way to control the screens of other apps through Siri. The other way round, opening the Siri app from the computer, asking in writing and reading the answer on screen, worked once on a real iPhone. It could be used to call "stop now" by voice.

### Covering the screen

An iOS app cannot cover other apps. So DroidPod's black screen is impossible with both A and B.

- Locking the screen covers it, but other apps cannot be controlled while it is locked.
- Setting the brightness to the lowest only makes it harder to see and does not cover it.
- Whether color filters or the dimming in Zoom can make it almost black is not confirmed.

### Stopping at once on the device

Pressing a volume key twice, as in DroidPod, cannot be carried over. An iOS app in the background cannot receive the volume keys.

| Method | A | B | Notes |
| --- | --- | --- | --- |
| Turn off Tailscale on the iPhone | Possible | Possible | Only ends the wireless connection. A cable or the same Wi-Fi may still be connected |
| Close the runner in the app switcher | Does not apply | Possible | Force-quits the app. A has no app to close |
| Put a shortcut on the Action button or Back Tap | Different | Different | The shortcut calls the gateway's Pause address. The network has to reach the gateway. This is closest to DroidPod |
| Restart | Possible | Possible | The DDI is gone and both stop. Sure but slow |

**Recommendation:** call Pause with a shortcut, and also explain turning off Tailscale for when that does not work. As in DroidPod, input that was already sent cannot be taken back.

### Where to open Funnel

According to the [Tailscale documentation](https://tailscale.com/kb/1223/funnel), Funnel works only on platforms that can run the Tailscale CLI. The Tailscale app on the iPhone has no CLI, so it cannot open Funnel.

- **Stage 1 (computer):** open Funnel in front of the gateway on the computer. All three operating systems have the CLI. On macOS the limits depend on which Tailscale is installed, so this has to be checked in practice. Only ports 443, 8443 and 10000 work.
- **Stage 2 (iPhone):** put Tailscale inside the program, as DroidPod does. [libtailscale](https://github.com/tailscale/libtailscale) has a function that turns on Funnel. Whether it works inside an iOS app is not confirmed.

**Never open the port of the runner (B) or the tunnel of A directly through Funnel.** The runner has no authentication. Only a gateway with OAuth may be open to the outside.

## Stage 2: moving into an iPhone app

DroidPod's advantage, "just the phone, without a computer", still has open problems here.

- For an iPhone app to reach the developer services of its own device, the only known way now is a local VPN such as LocalDevVPN. iOS can have [only one VPN on at a time](https://tailscale.com/kb/1105/other-vpns), so **it cannot be used together with the Tailscale app.** Putting Tailscale inside the app would solve this.
- Ordinary apps are suspended soon after going to the background. There is a public example ([iCTRL](https://github.com/OpenMinis/iCTRL)) of B's runner continuing in the background, so B may have the advantage in stage 2.
- A free Apple ID can install only three apps, which have to be renewed every 7 days.

## What the current structure leaves open

```
Agent ─ MCP + OAuth ─ Gateway (login, permissions, app blocking, Pause, log) ─ Phone ─┬─ A native
        (not yet)     (not yet)                                                      └─ B runner
```

- `Phone` in `src/phone.rs` is the only boundary. Both methods offer the same actions, so the gateway does not need to know which one it is.
- Coordinates are fractions of the screen (0 to 1). Taking image coordinates as DroidPod does can be converted in the gateway.
- Actions that are not possible answer `Unsupported`. A mix is possible too, where only features missing from one method go to the other.
- The runner, which has no authentication, listens only inside the iPhone or on the Tailscale address.
