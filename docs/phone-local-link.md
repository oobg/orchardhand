# Phone-local experiments

Use [an external host and Tailscale](start/first-start.md) to control apps. A free Apple ID is enough.
This page records separate experiments with display capture and pairing. Neither replaces the host.
[Runner Setup](guides/runner-setup.md) can exercise a button in its own interface.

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

## Testing pairing on the iPhone's Wi-Fi interface

In an earlier iPhone trial, the app resolved its own
[LocalOnly](https://developer.apple.com/documentation/dnssd/kdnsserviceinterfaceindexlocalonly)
record but Settings showed no entry. Advertising on Wi-Fi made the entry
appear and selecting it opened the device passcode prompt. Background time
expired before the app saved a pairing. The [completed pairing](spec/sources-control.md#pairing-without-a-cable)
used a separate Mac. We have not confirmed which TXT fields Settings requires.
The adapters are separate from Runner Setup. Its existing screen check
needs a runner and closes when the app leaves the foreground.

The prototype did not establish a complete pairing or an input session in another app.
See [the setup reference](reference/setup.md) for the pairing flow on the host.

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
