# Host connection measurements

These observations come from a Mac and an iPhone Air running iOS 27.2.1 on 2026-12-24.
For the current workflow, see [guided setup](start/first-start.md) and [connection management](cli.md#the-connection).

| Situation | Result |
| --- | --- |
| Cable | Status, capture, tapping and opening apps work |
| No cable, same Wi-Fi, Tailscale address | All of the above work. Through a Tailscale relay, a capture took about 4 to 9 seconds and a tap about 3 to 4 |
| Screen locked | Connecting and capturing went on for about a minute and a half. Captures slowed down to 19 to 25 seconds. The connection did not break after unlocking. Tapping while locked was not tested |
| Wi-Fi off, on cellular, new connection | **All 29 tries in 2 minutes were refused.** Tailscale ping worked at the same time |
| Wi-Fi off, on cellular, connection opened before | **Capturing and tapping worked for about 3 minutes.** Once it stalled for about a minute at the change |
| Wi-Fi on again | It came back by itself |

The measurements distinguish opening a connection from keeping one open.
The host now reuses its connection. If it drops, put the iPhone back on Wi-Fi before reconnecting.
A cloud VM running `ohand` also acts as an external host.

See [device observations](observations.md#connection) for the transition details,
[image restore](without-ddi.md) for restart behavior and [verification notes](contributors/verification.md)
for the scope of later checks.
