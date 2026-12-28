# First start

Run `ohand` on a computer with macOS, Windows or Linux. This host stays on while you use the iPhone remotely.
A free Apple ID is enough. The standard setup uses Tailscale and the iPhone's built-in developer services.

## 1. Prepare the host and iPhone

- Use an iPhone running iOS 27 or later. The iPhone 18 family is not supported yet.
- Sign in to [Tailscale](https://tailscale.com) on both devices and join the same trusted Wi-Fi for pairing.
- [Install `ohand`](install.md#install) on the host. The first interactive installation starts setup automatically.

For spoken instructions, see [Set up with VoiceOver](without-looking.md).

## 2. Pair your iPhone

To start or resume setup, run this on the host.

```sh
ohand setup
```

The first prompt asks if you use a screen reader. Type `y` for yes or press Return for no.
Setup displays instructions in English or Korean. Press Return to repeat the current instruction.

1. Open **Settings → Privacy & Security → Developer Mode** on the iPhone. Turn it on if needed,
   restart and confirm. If the switch is missing, [connect a cable once](connect.md#1-turn-on-developer-mode).
2. On the Developer Mode page, choose **Pair with orchardhand** and confirm.
3. Enter your passcode if asked, then the six digits shown on the host. Enter both **only on the iPhone**.
4. Keep the phone unlocked while setup connects. The host may [download developer files and request a signature](../reference/status.md#what-the-computer-requests).

**To use the terminal on your own**, press Control-C when setup offers to invite an agent.
Try the [first commands](first-commands.md). Run `ohand setup` again to use the saved pairing.

## 3. Invite an agent (optional)

Read [Safety](../safety.md) first. Run the agent on a separate computer or user account.
A [cloud agent](../guides/cloud-agent.md) needs a route to the host over Tailscale.

- **On the host**, type `c` and press Return to copy an invitation.
- **On the iPhone**, unlock it and press Return on the host. Choose **Invite an agent** and **Copy** on the page that opens.

Paste the invitation privately into the agent conversation. It works once and expires after 10 minutes.
If the page does not open, use `c` on the host.

The first invitation asks the agent to open Calculator and tap 7 only if the display is zero with no calculation
in progress. Ask what changed. If the agent skipped the tap, type `k` when prompted to stop waiting.
This keeps the agent connected. Leave any unfinished calculation alone.

Choose `y` to start the server at login. Otherwise, keep the terminal open while the agent works.

## After setup

- Run [`ohand take`](../access.md#take-control) to take your iPhone back. Use `ohand give` when you are ready to share it again.
- After restarting the iPhone, unlock it once. Use Wi-Fi to open a new connection.
- After restarting the host, sign in and run `ohand setup` if the server did not start automatically.
- Run [`ohand status`](../reference/status.md) for connection help or [`ohand invite`](../access.md#invite-an-agent) to add an agent.

See the [setup reference](../reference/setup.md) for device selection, saved pairings and unattended use.
