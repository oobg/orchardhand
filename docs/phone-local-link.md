# One screen frame on the iPhone

An iOS 27 app can ask the owner to share the display. We found no public
API for the app to pair the iPhone with itself as a developer host or press
7 in Calculator. Keep automatic input disabled. For an end-to-end test
within one app, use a button and a value that app owns.

## What the phone can start

Apple documents [display capture on iOS 27](https://developer.apple.com/documentation/screencapturekit/capturing-screen-content-on-ios)
through the system picker. The owner chooses what to share. Capturing only
the calling app cannot show Calculator. To keep full-display capture running
when the owner changes apps, the app needs the `screen-capture` entry in
[UIBackgroundModes](https://developer.apple.com/documentation/bundleresources/information-property-list/uibackgroundmodes).
That is a property list setting. Apple lists [Background modes](https://developer.apple.com/help/account/reference/supported-capabilities-ios)
for free developer accounts and describes no separate entitlement for this
picker. [Personal Team](https://developer.apple.com/help/account/basics/about-your-developer-account)
allows local development with Xcode. Signing, installing and running this
particular mode on a free profile remain unverified. Starting on the phone
assumes an app is already installed.

The [probe](../phone-link/DisplayProbe.swift) is separate from the app.
On a supported SDK, retain one `DisplayProbe(region:report:)` until the report.
It requires exclusive use of the system picker. Call `present()` from an
owner action. A selection starts a screen stream. The first complete frame
after startup triggers a stop before [Vision](https://developer.apple.com/documentation/vision/vnrecognizetextrequest)
checks a caller-supplied rectangle. Use normalized coordinates from the lower
left of an upright frame. The entire shared frame reaches the app even when
the rectangle is small. No frame or recognized text is saved or sent.

Call `stop()` locally to cancel. The report callback gives the outcome.
If startup or closure is still pending ten seconds after selection, the
probe reports `stopUnconfirmed` without waiting for iOS. It requests closure
even if startup is pending and retries if startup succeeds late. A closure
error gives `stopFailed`. In either case the owner should check the system
sharing controls. Ignore late results and require fresh approval to start
again. The deadline requires the app to be scheduled.

Use a tight rectangle around a single digit. Vision missed a lone 7, so the
probe lays three copies of that crop side by side in memory. A match means
Vision read one line as `777` with at least 0.9 confidence. All three copies
come from one observation. A cropped number or keypad label can also match.
The probe cannot identify the app,
verify orientation or occlusion, wait for a manual press or prove a change
from the previous value. Even a correct reading cannot confirm an input.
For a manual check, the owner can press 7 and inspect the display.

## Why the computer path stays separate

Apple describes [host pairing](https://support.apple.com/guide/security/physical-pairing-model-security-secadb5b6434/web)
and [app isolation](https://support.apple.com/guide/security/sec15bfe098e/web).
The [existing network path](../src/native.rs) reads a pairing file before
opening developer services. [UI automation](https://developer.apple.com/documentation/xcuiautomation/recording-ui-automation-for-testing)
uses a test environment. Neither gives an ordinary app permission to send
touches to other apps. We found no public entitlement to add that ability.

Local capture and recognition need no listener, VPN, Wi-Fi or cellular
connection. An existing VPN can stay configured. We did not test coexistence.
Our [computer setup](start/connect.md) pairs over the same Wi-Fi or by
cable. On Wi-Fi the paired computer can then request a connection. We have
seen iOS refuse new connections on cellular even with a working VPN.
Approval in Settings or VPN access alone proves no connection. The host
checks the responding phone against its pairing record. Disconnecting
that computer leaves no host for this path. Network
Extensions and Personal VPN require separate capabilities unavailable to
a free team. Neither is required here.

## Testing pairing on the iPhone's Wi-Fi interface

In an earlier iPhone trial, the app resolved its own
[LocalOnly](https://developer.apple.com/documentation/dnssd/kdnsserviceinterfaceindexlocalonly)
record but Settings showed no entry. Advertising on Wi-Fi made the entry
appear and selecting it opened the device passcode prompt. Background time
expired before the app saved a pairing. The [completed pairing](spec/sources-control.md#pairing-without-a-cable)
used a separate Mac. We have not confirmed which TXT fields Settings requires.
The adapters are separate from Runner Setup. Its existing screen check
needs a runner and closes when the app leaves the foreground.

1. For an owner-started attempt on trusted Wi-Fi, give the calling app
   [local network privacy](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy)
   entries. Set `NSLocalNetworkUsageDescription` to explain the temporary
   advertisement and list `_remotepairing-pairable-host._tcp` in
   `NSBonjourServices`. Request access in the foreground. Use system Bonjour.
   Direct multicast on iOS requires a separate entitlement.
2. Explain the steps and have the owner open Settings → Privacy & Security →
   Developer Mode, then switch back to the app. Only then bind a dual-stack
   TCP listener and pass it to [Offer](../src/pair/on_phone.rs).
   Bridge only `serde_json::to_vec(&offer.advertisement()?)` to
   [PairingAdvertisement](../phone-link/PairingAdvertisement.swift) in memory.
   The same offer supplies the TXT identifier, instance, authentication tag
   and responder identity. The [registration](https://developer.apple.com/documentation/dnssd/dnsserviceregister(_:_:_:_:_:_:_:_:_:_:_:_:))
   uses the actual port in network byte order. Port zero is invisible to browsers.
3. `PairingPublisher.start` picks the first usable Wi-Fi index
   in [system preference order](https://developer.apple.com/documentation/network/nwpath/availableinterfaces).
   The interface was `en0` in the trial. Its name can vary. There is no
   fallback to LocalOnly or all interfaces. Keep TCP unrestricted by interface
   so local routes can work. In `ready`, start `offer.accept` off the main
   thread and have the owner switch straight back to Settings. Enter the
   device passcode only in the system prompt.
4. Keep the publisher and listener alive across the switch. On cancellation,
   path loss, completion or [expiration](https://developer.apple.com/documentation/uikit/extending-your-app-s-background-execution-time)
   withdraw the service and drop the offer or cancel its future in `didStop`.
   Record only registration, list visibility, local TCP, code requested,
   setup finished and verification outcome. Never log the PIN or record.
   A missing list entry precedes the device-initiated RPPairing handshake.
   After selection the app responds as the device, displays the code privately
   after M1, and finishes SRP and encrypted M5/M6. Keep the record
   [pending](#keeping-a-pairing-while-verification-is-pending) until Pair-Verify succeeds.

The publisher's two-minute deadline is an upper bound. UIKit can expire
the [app's shared background time](https://developer.apple.com/forums/thread/85066)
much earlier. Starting more assertions cannot extend it. On expiration,
require a new owner action. For a longer user-started network operation,
[continued processing](https://developer.apple.com/documentation/backgroundtasks/performing-long-running-tasks-on-ios-and-ipados)
is a separate option to evaluate. Require immediate admission, show actual
progress and handle cancellation. It cannot guarantee time while the owner
is entering a passcode. This experiment uses only UIKit's short extension.

The phone app and its Rust bridge are not in this tree. The Rust tests use
a simulated phone. On a Mac, `phone-link/check.sh` checks Wi-Fi selection
and the Swift record format. Neither test exercises Settings.

### What happened after Pair-Setup

In two later iOS 27 trials, the app advertised on Wi-Fi, received the
Settings connection and sent the last Pair-Setup message (M6). The app
then tried the phone's own port 49152. Across 18 active interfaces and
32 addresses, none of 64 attempts returned a handshake reply. All 20
established TCP connections reset (`ECONNRESET`, 54). The tests covered
loopback, Wi-Fi IPv4 and link-local IPv6, and the Tailscale interface.
On loopback and Wi-Fi IPv4 the reset came 10–20 ms after the first request.
The same first request from a Mac received a reply over both IPv4 and
link-local IPv6. This isolates the failure to the local paths tested.
It does not identify which component reset the connections or prove that
the phone accepted M6.

The [first request](../src/identity.rs) carries no pairing identity.
Only after Pair-Verify does the [host](../src/native.rs) ask for a second
port and start TLS and CDTunnel there.

### Keeping a pairing while verification is pending

The [remote pairing command](../src/cli/through.rs)
saves a new record before trying the connection. For a phone experiment,
keep saving and verification separate in the same way.

1. Once setup has sent M6 and recovered the phone's key from M5, save
   `Pairing::to_bytes()` as a separate pending item in the
   [device-only Keychain](https://developer.apple.com/documentation/security/ksecattraccessiblewhenunlockedthisdeviceonly)
   before opening another connection. Check that the write succeeded.
   Leave the working record in place. Never log the record or PIN.
2. On a reset, timeout or app restart, keep the pending item. Retry
   verification with that record when an external path is available.
   Do not repeat setup or enable control. Mark that record as verified
   only after it passes Pair-Verify. Remove the pending copy only after
   the verified record is saved or the owner discards it.

### Where pairing and control run

**Run `ohand` on an external host for both pairing and control.** Use a
Mac, a home server or another trusted computer. [Pair over Wi-Fi or USB](start/connect.md)
and keep the pairing key on that host. It verifies the iPhone and opens
the control connection over Tailscale. A [remote agent](guides/cloud-agent.md)
can use the host's `ohand serve` connection without receiving the key.

This keeps Tailscale active on the iPhone and lets the phone app use a
free Apple Account. The Keychain procedure above is for the experiment
only. A free team cannot provision the [Network Extensions capability](https://developer.apple.com/help/account/reference/supported-capabilities-ios)
that a packet tunnel provider requires.

Apple's [packet tunnel guidance](https://developer.apple.com/documentation/technotes/tn3120-expected-use-cases-for-network-extension-packet-tunnel-providers)
does not support reinjecting outgoing packets locally. A second packet
tunnel would also conflict with [Tailscale on iOS](https://tailscale.com/docs/reference/faq/other-vpns).
Apple allows only one [enterprise VPN configuration](https://developer.apple.com/documentation/networkextension/netunnelprovidermanager)
to be enabled at a time. The exception for a separate Personal VPN does
not cover two packet tunnel providers.

## What a different app would need

A target app can expose a specific [App Intent](https://developer.apple.com/documentation/appintents/creating-your-first-app-intent)
to Shortcuts. An owner-run shortcut would need a harmless action with an
observable result. Opening a URL only shows that an app accepted a link.
Our [stop shortcut](../src/serve/shortcut.rs) needs a server, and the
[link rules](../src/app_link.rs) apply to commands from a host. Neither path
provides a phone-only action in another app.
Signing the probe would still leave this part missing.

## What we checked without a phone

Run [the checks](../phone-link/check.sh) on a Mac with Xcode using
`phone-link/check.sh`. With Xcode 26.6 the iOS 26.5 SDK built the unsigned
stream state and Vision reader. That SDK lacks ScreenCaptureKit for iOS,
so the picker and stream adapter compiled only against macOS. No picker
was presented. An Xcode 27 build and real iOS 27 permissions, frames,
background operation and stopping remain unverified.

On a synthetic single-digit fixture, Vision revision 2 with repeated crops
matched 7 at six crop widths and rejected the other nine digits at each
width. It also rejected a blank area, a 7 outside the region and three
multi-digit examples. The fixtures use one font at a known position.
The stream tests hold startup and closure past the deadline, then release
each callback to check that the result stays unconfirmed. The positive
stream test injects a match to check reporting and cancellation.
It provides no evidence that Calculator can be read.

The [separate scheduling model](../phone-link/tests/FrameComparison.swift)
uses numbered events and invented region versions. With and without each
optimization, four observations still cost four frame acquisitions. Ignoring
repeats reduced modeled reads from four to two when only a clock changed
before the final value changed. Replacing queued work during a slow read
also reduced four reads to two. Only the latest change was accepted.
Rotation, occlusion, loss of permission, stop and a gap followed by a late
event invalidate pending work. These are operation counts, with no timing,
power or device measurements. The model assumes a trusted context check
and a sequence covering every event. The stream provides no such guarantee.
A missing final event cannot be detected from a sequence gap alone.
