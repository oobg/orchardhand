# Using an iPhone without the developer disk image (DDI)

As of 2026-12-24. We compared the list of services before and after mounting the image on an iPhone Air with iOS 27.2.1. Developer Mode was on in both cases.

> **Later the same day:** the restore in `main` was rewritten and has worked once after a restart. See [the control module record](spec/sources-control.md). Statements below about committed code that stopped are about the version before that.

## Conclusion

- **Today's methods A and B need the DDI.** Screen capture, tapping a point, the clipboard, opening apps and starting the runner are all in services that appear with the DDI.
- **The accessibility service is there even without the DDI.** It may be a way to read the text on screen and press elements, so it is the first thing worth trying. It has not been tried yet.
- **Siri cannot replace the DDI.** It can only do what apps have opened up in advance, and it cannot read the screen and return it to the computer.
- **Instead of doing without the DDI, `ohand` mounts it automatically.** However, the committed code stopped on a restarted iPhone. A fixed test build mounted it without a cable.

## By feature

"List" means that we only checked on a real iPhone whether the service is there. Whether that service really works is noted separately.

| Feature | Without the DDI | Evidence |
| --- | --- | --- |
| Wireless pairing and tunnel | Possible | Confirmed directly. The tunnel opened even before the image was mounted (cable) |
| Screen capture | Impossible | List. `screencaptureservice` appears with the DDI |
| Tapping a point, buttons, keyboard | Impossible | List. `hid.*`, `displayservice` |
| Clipboard | Impossible | List. `pasteboardservice` |
| Opening apps | Impossible | List. `appservice` |
| Starting the runner (B) | Impossible | List. `testmanagerd.remote` |
| Reading text on screen, pressing elements | Not confirmed | `axAuditDaemon` is in the list. go-ios has code that moves through elements, reads them and presses them. This service has no tapping of points and no text input |
| Listing and installing apps | Looks possible | `installation_proxy` is in the list |
| Photo folder, app document files | Looks possible | `afc` and `house_arrest` are in the list |
| Reading notifications | Looks possible | Bluetooth ANCS does not depend on the DDI or Developer Mode. See [the comparison](droidpod-parity.md#notifications) |

## Going through Siri

| Can do | Cannot do |
| --- | --- |
| Run actions that an app opened up through App Intents | Look at the screen of any app and tap |
| Run shortcuts: messages, reminders, calendar, device settings | Return what is on screen to the computer |

- It was [reported](https://www.eyerys.com/articles/news/apple-opens-siri-ai-integration-third-party-apps-expanded-app-intents-ios-27p3) that from the iOS 27.3 beta, Apple lets every app connect actions to Siri through App Intents. Each app has to add support. This is a secondary source, so it has to be checked again in Apple's documentation.
- **The problem is how to call Siri from the computer.** Pressing the Siri button or entering a request as text currently uses the same service as tapping a point, so it needs the DDI. With App Intents in iOS 27.3, Siri could also call features of an orchardhand app, but the direction is from Siri to us. To start without the DDI, the iPhone has to fetch the request first. For example, a shortcut could call an address on the computer to get its task.
- On a real iPhone, we opened the Siri app (`com.apple.campo`) from the computer, asked in writing and got an answer. Voice Siri opened but did not take text. Opening the app, tapping and key input need the DDI, so **this is not a way that works without the DDI.**
- There is a [user report](https://talk.macpowerusers.com/t/shortcut-wont-run-unless-iphone-is-unlocked/34878) that shortcuts are sometimes blocked on a locked iPhone. We have not checked this on iOS 27.

So Siri and shortcuts should be **a fast path, not a replacement for controlling the screen.** Do what a shortcut can do, such as adding an event or sending a message, with a shortcut, and the rest by controlling the screen. The owner's "stop now" could also be a shortcut called through Siri.

## Mounting it again after a restart without a cable

The DDI is gone after a restart. This is what mounting it again needs, and what has been confirmed.

| Needed | State |
| --- | --- |
| Opening a tunnel to the Tailscale address without the DDI | Confirmed directly. We could connect even after a restart had removed the DDI |
| The mount service inside the tunnel | Confirmed directly. `mobile_image_mounter` was in the list before the image was mounted |
| Sending the image (about 19MB) wirelessly | Confirmed directly. It took 71 seconds with a test build |
| A signature from Apple's server | We confirmed directly that a new one is fetched when mounting over the cable. After the restart, the signature left on the iPhone was used again. Fetching a new one needs internet on the computer, and the chip identifier of the device goes to Apple |
| The first unlock after a restart | A person has to do it. We assume that Tailscale comes back after the unlock. The iPhone also has to be unlocked while the image is mounted |

What we saw directly on a restarted iPhone is in [the observations](observations.md#restart).

Without Wi-Fi the iPhone accepts no connection. So if it restarts where there is only cellular, we expect that it cannot be restored until it is back on Wi-Fi.

## Where the image comes from

- The image is Apple's work and comes with Xcode. The Xcode 26 license agreement **forbids putting it on a website or server, or redistributing it,** unless Apple allows it. So this repository and its releases do not contain the image.
- We found no address where Apple offers it without Xcode. `ohand` downloads build 27C47 from the public mirror [doronz88/DeveloperDiskImage](https://github.com/doronz88/DeveloperDiskImage) and keeps it on the computer. The mirror's MIT license is not a permission for Apple's files. **We found no evidence that Apple allowed this mirror.** pymobiledevice3 uses the same mirror.
- To lower the risk, a Mac could use the image from an installed Xcode, and users of other systems could supply it themselves. That moves away from the goal of working without a Mac. The owner has to make this choice.

## The iPhone 18 family

According to the mirror, the format used today (Personalized) does not work on the iPhone 18 family, which needs the Cryptex format. idevice has code for it, but `ohand` does not include it yet.
