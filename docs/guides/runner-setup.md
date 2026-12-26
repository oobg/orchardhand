# Try one button on the iPhone

On an iPhone running iOS 27 or later, open **Runner Setup → Try one button in this app → Allow one press**. After three seconds the app
presses its own **Add one** button and reads the count again. **Stop** closes this local session
and cancels a pending press. It cannot undo a press. Leaving the page or the active app closes
the session too. A new session ignores old requests.

Once installed, this action needs no computer, pairing file, Wi-Fi, VPN, test host or screen
recording. It works only inside Runner Setup. It does not establish a connection to another app.
The app checks the number displayed by its own label before and after the button action.
The button and label stay above the scrolling instructions. Before the press the app checks
the count again, the foreground window, clipping and touch targets at nine points per view.
A change, a clipped view or a blocked target cancels the press. These checks cannot detect
every system overlay.
If it cannot confirm an increase of one, check the count yourself before trying again.

## Get the app

Runner Setup is the ordinary iPhone app in the [runner build](../../.github/workflows/runner.yml).
The [existing runner](runner.md) is a separate UI test host. Its computer starts and maintains
the test session. Opening a test host icon is not a supported way to start this setup screen.

Open [RunnerSetup.xcodeproj](../../runner/Setup/RunnerSetup.xcodeproj) in Xcode on a Mac. In
**Signing & Capabilities**, choose your team, a unique bundle identifier and automatic signing.
Choose your iPhone as the destination and run the app. The unsigned CI artifact
`runner-setup-unsigned` needs signing before installation. Neither path provides a first install
from the iPhone alone. Use an Xcode version that supports your iOS version.

The deployment target is iOS 17 so older SDKs can build the app and earlier phones can show
the instructions. Both actions require a physical iPhone running iOS 27 or later at runtime.

A free [Personal Team](https://developer.apple.com/help/account/basics/about-your-developer-account)
allows three apps per device, three devices and ten App IDs. Provisioning expires after seven days.
Rebuild and reinstall then. This app needs no special capability. Use your account only in Xcode.

## Control other apps from a computer

For an unpaired iPhone, use [first start](../start/first-start.md) and run `ohand setup` on a
trusted computer. Use an iPhone with iOS 27 or later. The iPhone 18 family is not supported yet.
Keep the iPhone unlocked. Join the same Wi-Fi only if you trust it. Approve only a pairing you
started. Enter the passcode and pairing code on the iPhone.

[Developer Mode](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device)
is under Settings → Privacy & Security. Start pairing from the computer if the switch is missing.
Enabling it reduces security, restarts the phone and requires confirmation. For development
signing you may need this step before you can open Runner Setup.

The app checks the OS version and whether a [network path can use Wi-Fi](https://developer.apple.com/documentation/network/nwpath/usesinterfacetype(_:)).
That can include a tunnel. Network trust, model support, lock state, Developer Mode, VPN state and
pairing stay unknown. It reads no network name or pairing file. A different VPN can interrupt
existing routes. If you need the current connection, leave it alone. Setup never changes a VPN.

## Check an already running local runner

Only if you have already [installed and started the runner](runner.md), use `ohand start` with
its bundle ID and **without** `--bind` or `--port`. Keep that computer connected. In Runner Setup,
choose **Allow one screen check**. The app asks only the existing listener at `127.0.0.1:8100`.
It opens no port. A runner listening on a VPN address is outside this check.

1. A ready reply to `GET /status` allows one screen request. A missing or invalid reply tells you
   nothing about pairing.
2. `GET /source?format=json` may return private screen text. The app looks for the fresh visible
   marker on its own sheet and discards the response. The runner has no authentication. A match
   confirms only that the reply included that marker. Access to other apps remains unknown.
3. **Cancel** or leave the app to cancel outstanding work and discard late replies. A sent request
   cannot be recalled. Cancelling here does not stop a test host, discard its inputs or disconnect
   agents. Stop the runner from its computer. This app cannot confirm that an external session ended.

## What Apple documents

- [Xcode 27](https://developer.apple.com/documentation/xcode-release-notes/xcode-27-release-notes)
  supports pairing a nearby iPhone over the network from Device Hub. We found no public API for
  an ordinary iPhone app to pair the phone with itself or authorize its own
  [UI test session](https://developer.apple.com/documentation/xcuiautomation).
  The [app sandbox](https://support.apple.com/guide/security/security-of-runtime-process-sec15bfe098e/web)
  limits access to other apps. Runner Setup uses [UIKit control actions](https://developer.apple.com/documentation/uikit/uicontrol/sendactions(for:))
  only on a button it owns.
- A [custom packet tunnel](https://developer.apple.com/documentation/networkextension/nepackettunnelprovider)
  would require a provider extension, the signed `com.apple.developer.networking.networkextension`
  entitlement with `packet-tunnel-provider`, matching provisioning and approval to add a VPN.
  [Free teams lack Network Extensions and Personal VPN](https://developer.apple.com/help/account/reference/supported-capabilities-ios).
  Even paid provisioning grants no pairing or UI test authorization. Apple
  [limits packet tunnel use](https://developer.apple.com/documentation/technotes/tn3120-expected-use-cases-for-network-extension-packet-tunnel-providers).
  No tunnel is included.

## Verification

On macOS, `runner/Tests/run.sh` exercises the session with an in-memory counter and fake runner
replies. The unsigned build compiles the UIKit button and SwiftUI screen. Neither check runs the
app on an iPhone. Signing, installation, VoiceOver, button interaction and a live runner remain
unverified on hardware.
