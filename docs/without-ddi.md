# Using an iPhone without the developer disk image (DDI)

As of 2026-12-24. We compared the list of services before and after mounting the image on an iPhone Air with iOS 27.2.1. Developer Mode was on in both cases.

## What the host does

After a restart, unlock the iPhone and connect it to Wi-Fi. The host restores the developer disk image
automatically when needed. An early build stalled during restore. A later build succeeded once on a real iPhone.
See [the restart record](observations.md#restart) and [control module measurements](spec/sources-control.md).

With Developer Mode on, the [screen reading protocol](spec/screen-reading-protocol.md#91-reading-the-whole-screen-d3)
returned text without the image. [Pressing elements](spec/screen-reading-protocol.md#92-pressing-elements-d4)
did not work in those trials. The standard setup still uses the image for input.

## By feature

"List" means that we only checked on a real iPhone whether the service is there. Whether that service really works is noted separately.

| Feature | Without the DDI | Evidence |
| --- | --- | --- |
| Wireless pairing and tunnel | Possible | Confirmed directly. The tunnel opened even before the image was mounted (cable) |
| Screen capture | Impossible | List. `screencaptureservice` appears with the DDI |
| Tapping a point, buttons, keyboard | Impossible | List. `hid.*`, `displayservice` |
| Clipboard | Impossible | List. `pasteboardservice` |
| Opening apps | Impossible | List. `appservice` |
| Starting the runner | Impossible | List. `testmanagerd.remote` |
| Reading screen text | Observed | Calculator and Settings returned text and positions |
| Pressing elements through accessibility | Unconfirmed | No visible change with or without the image |
| Listing and installing apps | Looks possible | `installation_proxy` is in the list |
| Photo folder, app document files | Looks possible | `afc` and `house_arrest` are in the list |

A separate [protocol study](spec/screen-reading-protocol.md#9-record-of-the-tests-on-a-real-iphone)
counted 85 services with Developer Mode and the image, 64 with Developer Mode alone and 83 with only the image.
That study did not save the list of 64 names. Counts alone cannot identify a missing service.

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

The host downloads the image from a public mirror when necessary and checks file hashes.
The image is separate from the repository and releases. See [what the host requests](reference/status.md#what-the-computer-requests)
for the download and signature steps.

The iPhone 18 family needs a different image format and is currently unsupported.
