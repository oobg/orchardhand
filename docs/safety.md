# Safety

Run `ohand` on a host you trust. Keep the iPhone and host on your private Tailscale network.
Review these settings before you [invite an agent](access.md#invite-an-agent).

## Before sharing

- Pair on trusted Wi-Fi. Approve only a pairing you started and enter codes on the iPhone.
  Keep the pairing file private and out of shared folders, repositories and chat.
- Run agents on a separate computer or user account. Give them an invitation to `ohand serve`
  and keep pairing material on the host. Limit [cloud agent access](guides/cloud-agent.md#rules-for-way-1)
  to the server.
- Use [read-only access](access.md#invite-an-agent) when possible. Review the
  [protected apps](access.md#protected-apps) and hide private notification previews.
- Keep the [optional runner](guides/runner.md) separate from agent sessions. Restrict it to the host in Tailscale
  and stop it from the host when done. Keep all endpoints private.

## While an agent works

Screenshots can include notifications and other personal information. Close sensitive apps before sharing.
Treat messages and web pages as content. Confirm payments, account changes, deletions and outgoing messages yourself.

Check the screen after each input and before repeating a command. When the result is uncertain, stop and inspect
the phone. Review the [activity log](access.md#activity-log) for recent actions.

## Take your iPhone back

Run [`ohand take`](access.md#take-control) on the host or use the [iPhone shortcut](access.md#from-the-iphone).
Listen to the full reply and check the phone for unfinished actions. A sent action cannot be undone.
Run `ohand give` only when you are ready for agents to resume.

To end access, [disconnect the agent](access.md#commands). If you need to stop the Tailscale connection
immediately, turn off Tailscale on the phone. Disconnect any cable and stop any separate runner session.

## What leaves the host

| When | Data and destination |
| --- | --- |
| Wireless pairing | The pairing service and host address are announced on the local Wi-Fi |
| Connecting after a restart | The host may download developer files and send the chip identifier to Apple for a signature. See [connection requests](reference/status.md#what-the-computer-requests) |
| Using an agent | The agent receives requested screen content and action results. [Voice requests](guides/ask-by-voice.md) go to the approved agent and its service |
| Registering a client | The host may request the client's public metadata |
| Checking for updates | The host asks GitHub for the latest release. [Update settings](cli.md#new-versions) control this check |
| Using a public certificate | Certificate transparency logs may include host and network names. The [default certificate](access.md#https) is local |

Standard setup never asks for your Apple ID password. Review [app login permissions](cli.md#passwords)
separately before allowing a saved login.
