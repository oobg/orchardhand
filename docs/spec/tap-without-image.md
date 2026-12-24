# Tapping without the developer image: candidates

**We found no way to tap in every app over the network alone without the image.** Pressing elements, which we tried earlier, seems to work only in apps you develop yourself. The ways to tap in many apps without the image are iPhone Mirroring and a real Bluetooth input device. Both need a Mac or a device near the iPhone.

The research was done on 2026-12-24. It takes Developer Mode to be on. **None of the candidates below was tested on a real iPhone.** We did not look for vulnerabilities, jailbreaks, or ways around signing or permissions.

## 1. Why pressing elements did not work

**The most likely reason is that the app was not developed by us.**

- The Apple developer forum has the same symptom. The question says that the button to perform an action in Accessibility Inspector has no effect in the Calendar app. The answer explains that the element hierarchy and performing actions work only in apps you develop yourself, and that this is intended. [F1]
- Calculator and Settings, where we pressed, are not apps we develop either. It also fits that the result was the same with and without the image.
- We **assume** that `allowDeveloperAttributes: NO` in the device log points to this restriction. We found no public document that says what turns this value on. It may depend on whether the app is signed for development, but we did not check.

The original of F1 could not be opened because of a page that checks for humans. We read only what the search results showed.

We do not look for a way to lift this restriction. **Other actions of the same service are likely to be restricted in the same way.**

| Action or request | What is known |
| --- | --- |
| `AXAction-2010` | Activate. go-ios gave it this name. |
| `AXAction-2006`, `AXAction-2007` | **We do not know what they mean.** They are not in public documents. The `일반` (General) row in Settings had them and the `5` in Calculator did not. They may have to do with scrolling, but that is an assumption. |
| `deviceElement:setValue:attribute:` | Going by the name, it changes the value of an element. It is not a tap. |
| `deviceUpdateAccessibilitySetting:withValue:` | Changes an accessibility setting. The names in the allowed recording are invert colors, increase contrast, reduce transparency, reduce motion and text size. Full Keyboard Access and Voice Control were not among them. |

## 2. Services without the image

**We assume that the HID and screen services come from the image.** The names of the services without the image were not saved, so this cannot be settled yet.

| State | Number of services | HID |
| --- | --- | --- |
| Developer Mode on, image present | 85 | Present |
| Developer Mode on, no image | 64 | **Names not saved** |
| Developer Mode off, image present | 83 | Present |

There are three reasons for the assumption.

1. The code description of idevice (MIT) says that `dtuhidd`, which handles HID, is a program in the image.
2. With Developer Mode on, the difference between having and not having the image is 21. In the image that comes with Xcode on the Mac we found 12 names of remote services, all of them in the list of 85. Of the 85, 9 are `com.apple.coredevice.*` and not among these 12. **Together they make 21, which matches the difference.**
3. The 9 are `hid.indigo`, `hid.universalhid`, `hid.universalhidservice`, `displayservice`, `screencaptureservice`, `devicecontrol`, `configuration`, `locationservice` and `pasteboardservice`.

The image on the Mac was build `17F113` and had no HID names. It may be a different edition from the image mounted on the iPhone. We read only the names in the service configuration files of this image and did not analyze its programs.

**Apple's documentation does not say whether Apple Device Hub uses the image.** It says that you can see and control the screen of a real device. [H1] It also explains that with Developer Mode off, the device cannot be viewed or controlled remotely. [H2] If the assumption above is right, Device Hub also uses the services from the image. Opening the screen in Device Hub without the image may make the Mac mount the image automatically, so check the state of the image before and after.

## 3. Candidates

The chance is rated by whether it can tap in apps of other companies without the image.

| Candidate | Evidence | Needs | Chance | Test |
| --- | --- | --- | --- | --- |
| iPhone Mirroring | Apple's feature to tap, swipe and type from a Mac [M1] | A Mac with Apple silicon or T2, the same Apple account, Bluetooth and Wi-Fi, a locked iPhone nearby. Not available in the European Union | **High.** Not from far away | Open Calculator without the image and press `5` from the Mac |
| Bluetooth keyboard and Full Keyboard Access | Move with Tab and activate with Space [K1] | A small board that acts as a keyboard, a change in the iPhone's settings and pairing | **High.** The board has to be near the iPhone | With a real keyboard, move to `5` in Calculator, press it, and check by reading the whole screen |
| Bluetooth mouse and AssistiveTouch | Move a pointer on screen and press [P1] | As above | **High.** Matching coordinates is extra work | Press with a real mouse. Then compare the distance moved with the distance on screen |
| Switch Control on a Mac | Control the iPhone with a switch connected to the Mac [S1] | The same Wi-Fi and Apple account, Switch Control turned on on the Mac | Medium. Scanning is slow, and we do not know whether a program can drive it | Connect to the iPhone from the Mac and choose `5` |
| Voice Control | Press items on screen by voice. Supports Korean [V1] [V2] | A change in the iPhone's settings, a speaker within hearing | Medium. Noise and wrong recognition | Play "5 탭하기" ("Tap 5") on the Mac's speaker |
| Shortcuts automation and App Intents | Can run without asking when a message or email arrives [A1] | A shortcut made in advance, and an app that offers the action | **High only for fixed actions.** Cannot press any button | Run a shortcut that opens an app with one message |
| Safari WebDriver | Puts one-finger touches into a web page [W1] | Remote Automation turned on, a Mac. The document says a cable is needed | **High only for web pages in the automation window** | Press a button on a test web page |
| Web Inspector | Handles Safari and web views that allow inspection from a connected Mac. After using a cable once, it also works over the network [W2] | Web Inspector turned on | Medium, only for web pages | Run a script that presses a button on a test page |
| Pressing elements in our own app | The answer that it works in apps you develop yourself [F1] | Install an app that we signed | **High only for our app** | Press in a test app and look at `allowDeveloperAttributes` |
| FaceTime remote control | Can tap and swipe on the other person's screen [T1] | One more device with iOS 18 or later, an entry in Contacts, permission every time | Low. A person has to allow it | Not doing it |
| Using the HID service without the image | Possible only if the assumption in section 2 is wrong | Nothing | **Low** | Read the service names without the image |
| XCTest or WebDriverAgent | Apple's test feature that controls apps | A signed app, `testmanagerd` | **Low.** The name of this service is in the image | Not doing it |

The list also had `com.apple.private.siriappintentsd.orchestrator`. Its name suggests App Intents, but there is no public document, so we left it out.

## 4. Recommended order

1. **Read the service names once without the image.** This presses nothing and changes no setting. Do it before mounting the image the next time the iPhone has to be restarted anyway. Do not restart only for this test.
2. **Read the descriptions of 2006 and 2007.** See whether the device gives a human-readable name with each action. This moves the focus, so a green border shows for a moment. No press is sent.
3. **Try Full Keyboard Access with a real Bluetooth keyboard.** If it works, decide whether a small board is worth it. It changes the iPhone's settings, so it needs the owner's consent.
4. If a Mac is always next to the iPhone, iPhone Mirroring is the simplest.

**If the goal is to tap in every app from far away, the current way of keeping the image is the most realistic.** Making the image come back reliably after a restart is better than finding a new way to tap.

## 5. Sources

| Mark | Source |
| --- | --- |
| F1 | [Accessibility Inspector's actions not working on iOS devices](https://developer.apple.com/forums/thread/723880). Read only through search results |
| H1 | [Interacting with your app in Device Hub](https://developer.apple.com/documentation/xcode/interacting-with-your-app-in-device-hub) |
| H2 | [Manage Device Hub access on your iPhone](https://support.apple.com/guide/personal-safety/ips37dbab2a1/web) |
| M1 | [iPhone Mirroring](https://support.apple.com/en-us/120421) |
| K1 | [Control iPhone with an external keyboard](https://support.apple.com/guide/iphone/ipha4375873f/ios) |
| P1 | [Use a pointer device with AssistiveTouch](https://support.apple.com/en-us/111775) |
| S1 | [Use Switch Control to control another Apple device](https://support.apple.com/en-us/118667) |
| V1 | [Use Voice Control to interact with iPhone](https://support.apple.com/guide/iphone/iph2c21a3c88/ios) |
| V2 | [iOS Feature Availability](https://www.apple.com/ios/feature-availability/) |
| A1 | [Add automations to Shortcuts](https://support.apple.com/guide/shortcuts/apdfbdbd7123/ios). There is also a user report that it asked for confirmation. |
| W1 | [WebDriver is Coming to Safari in iOS 13](https://webkit.org/blog/9395/webdriver-is-coming-to-safari-in-ios-13/). From 2019 |
| W2 | [Inspecting iOS and iPadOS](https://developer.apple.com/documentation/safari-developer-tools/inspecting-ios) |
| T1 | [Request or give remote control in a FaceTime call](https://support.apple.com/guide/iphone/iph5d70f34a3/ios) |

The numbers of services and the device log come from the tests in the [screen reading protocol](screen-reading-protocol.md). The names of the 85 and 83 were checked in test output saved the same day.
