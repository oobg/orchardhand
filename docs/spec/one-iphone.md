# Set up and check control on one iPhone

The first goal is to pair and verify one tap on the iPhone itself, without a computer, a saved pairing or an agent
account. This proposal has not been tried on a device.

[Setup](../reference/setup.md) already pairs over Wi-Fi and invites an agent to press 7 in Calculator. It can run
on a PC. Even [pairing for a cloud agent](https://github.com/oobg/orchardhand/issues/220) needs a nearby computer.

## First acceptance check

1. Start on trusted Wi-Fi with an unlocked iPhone on iOS 27 in portrait. Start pairing and let the owner confirm in
   Settings. If Developer Mode is off, wait for restart and confirmation. If the switch stays hidden, explain that
   [pairing with a computer](../start/connect.md) may be necessary and stop.
2. Keep pairing credentials on the phone. Disclose any download and who receives device details. Warn that a
   temporary local VPN may disconnect the current VPN. Cancel either pairing or VPN approval and expect no input
   or sharing.
3. Report **Connected** when the paired phone answers. Let the owner start the check. With Calculator at 0, tap 7
   once. Report **Verified** only when a fresh view shows 7. An unchanged 7, a lost tap or an unreadable result
   leaves the check **Unverified**. Never repeat the tap automatically.
4. Deny microphone access and repeat. Both runs must work without sign-in, invitations or sending pictures or audio
   off the phone. Close the temporary VPN and remind the owner to reconnect the previous one.

## Later acceptance checks for voice

Reuse the [voice rules](../guides/ask-by-voice.md) and [app protection](../access.md#protected-apps).
Stopping must work even when the [shortcut](https://github.com/oobg/orchardhand/issues/50) cannot reach its server.

- Name who receives speech, replies and the full screen, including banners. Refuse sharing and verify no media leaves.
  Approve sharing and check that the stop control remains visible across apps.
- Ask by voice for two plus three, then add one. Expect to hear five, then six. Speech grants no approval.
  Block input and pictures in protected or unidentified apps.
- Try spoken Stop, the sharing control, two minutes of silence and a dropped connection separately. Each ends input
  and both streams locally. Discard queued actions and late replies. Only the owner can restart. Keep media and
  dictated words out of logs.

## Evidence and limits

The [beta invitation](https://testflight.apple.com/join/v1aUvTQM) describes standalone use from build 14.
The [guide](https://mobile-dive.web.app/#setup) and [privacy notice](https://mobile-dive.web.app/privacy)
describe a local tap check before sign-in, follow-up requests and stopping from the sharing indicator.
Spoken Stop and the pass criteria above are our requirements.

- **Cellular.** The guide describes a manual Airplane Mode cycle to start on cellular after Wi-Fi setup.
  [Our computer connection](../observations.md#connection) survived a switch to 5G, but new connections failed.
  Check both cases separately on one phone. After a drop, request Wi-Fi.
- **VPN.** [Apple](https://developer.apple.com/documentation/networkextension/netunnelprovidermanager) allows one
  enterprise VPN configuration at a time. A personal VPN can coexist. Assume no simultaneous access to
  [our private network](../start/connect.md) until verified.
- **AI access.** The beta is free. The guide lists paid plans, a limited trial and metered calls. Eligibility for
  a free cloud account is unclear. The experimental free local model needs 8 GB of memory and a 2.6 GB download.
  Its privacy notice reports a local log of speech and input.
- **Apple accounts.** [Personal Team profiles](https://developer.apple.com/help/account/basics/about-your-developer-account)
  expire in seven days and cannot distribute apps. Check [VPN capabilities](https://developer.apple.com/help/account/reference/supported-capabilities-ios)
  separately. [Developer Mode](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device)
  is needed here for control. Joining the beta alone does not require it.
