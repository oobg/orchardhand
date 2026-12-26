# Set up and check control on one iPhone

First verify one tap without a computer, a saved pairing or an agent account. These are proposed checks.
We have not tried this path on a real iPhone.

Reuse [setup's Calculator check](../reference/setup.md), the [input safeguards](../cli.md),
[app protection](../access.md#protected-apps) and [voice rules](../guides/ask-by-voice.md).

## Pair and check one tap

1. Start on trusted Wi-Fi with a supported iPhone on iOS 27, unlocked and upright. Guide the owner through pairing
   in Settings. If Developer Mode is off, wait for restart and confirmation. If the switch stays hidden after
   reopening Settings, explain why a computer may be needed and stop.
2. Keep credentials on the phone. Before downloading device support, identify who receives the request and device
   details. Stop if verification fails. Warn that a temporary local VPN may disconnect the current VPN.
   Cancel either approval and check that no input or sharing follows.
3. Show **Connected** when the paired phone answers. With Calculator at 0, let the owner start the check.
   Tap 7 once. Show **Verified** only if a fresh view shows 7. An unchanged 7, lost tap or unreadable result
   leaves the check **Unverified**. Never retry automatically.
4. Repeat with microphone access denied. Both runs must work without sign-in, invitations or sending pictures
   or audio off the phone. Close the temporary VPN and explain how to reconnect the previous one.

## Recover without replaying actions

- Try restart, revoked trust, a different device and a lost connection separately. Show one next step.
  Recheck identity and device support after unlocking. Never resume sharing or queued input automatically.
- After Wi-Fi setup, check a switch to cellular, a fresh cellular start and reconnection after a drop separately.
  Require a fresh result each time. On failure, request Wi-Fi. Leave radio settings to the owner.
- Cancel a VPN change and verify the previous connection survives. Accept it and check that local Stop works
  even if the previous network disappears.

## Start, continue and stop a conversation

- Start from the current app by voice, Action button, Control Center or Lock Screen. Require unlock first.
  Identify recipients of speech, replies, actions and the full display, including banners. Decline microphone
  or screen sharing and expect no media or input. Keep sharing visible and stoppable across apps.
- Ask for two plus three, then add one. With speech enabled, expect five and six. Accept each voice, text or
  notification reply once. Hide previews by default. Show replies and connection problems in the app if alerts
  are off. Speech and notifications never authorize sending, buying or deleting.
- Switch apps, scroll a sample list, hold an item and verify its saved state. Check mixed Korean and English
  and a layout needing on-screen keys. Stop on changed focus or unknown layouts. Block pictures and input
  in protected or unidentified apps.
- Try spoken Stop, another Action button press, the sharing indicator, two minutes of silence, permission
  withdrawal and connection loss separately. End input and both streams locally. Release held keys and fingers.
  Warn if release is uncertain. Ignore late replies. Only the owner can restart.

## Choose where work happens

- Separate app signing, Developer Mode and service eligibility. Failed sign-in and expired trials must leave the
  tap check usable. Disclose charges, retention and separate speech and screen recipients before remote use.
  Ask again before changing providers.
- For local processing, show memory and download requirements first. Verify a simple request offline after setup.
  Explain when a search leaves the phone. Never silently switch to remote processing.
- Log only counts, timing and outcomes by default. Let the owner inspect, copy a redacted report, clear or disable
  diagnostics. Explain what remains after each step when signing out, forgetting the pairing, revoking trust
  in Settings and removing the VPN profile.
