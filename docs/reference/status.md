# `ohand status`

It checks whether this computer can reach the iPhone. If it cannot, read the cause and the next step.
A connection alone tells you nothing about screen reading or taps.

```
$ ohand status
Connected from this computer.
Screen reading not checked.
Input not checked.
Way: over Tailscale, direct
Locked: no
Battery: 83%, charging
Developer Mode: on
Developer image: mounted
Last failure: 2 hours ago. There was a connection, and it broke.
```

In a terminal on a computer that is set to Korean, it says the same in Korean sentences, all on standard output. Agents and scripts get the
English lines.

What nobody could tell is `unknown`, and `null` in JSON. The answer does not wait for less important facts: the battery
and the way get 0.15 seconds after the rest is there, and then stay unknown.

An iPhone that does not say within 10 seconds what is in front counts as `no_answer`, even with a connection. The wait for
other requests does not count: while a command or batch is running, the answer is `connected` with `in_use`.

`apps_silent` is only known after `ohand open` got no answer in time over the connection that is still open, and any later
answer about apps ends it. This was seen on one iPhone, and restarting it helped that one time. Why it happens is not
known. A list of apps without an answer does not count, because apps can open all the same.

When there is no connection or no answer, the exit code is 1 and the text goes to standard error. `--json` always prints one object
to standard output.

**How it was tested:** with a pretend iPhone and a stand-in for the `tailscale` command. A real iPhone told its battery in
time all 60 times that `iphone_status` asked, which asks in the same way. Whether it is right about charging was not checked.

## Before inviting an agent

While setup waits for you to invite an agent, it pauses these checks. Press Control-C before making the
invitation. Run `ohand setup` again after the check to continue with the saved pairing.

On the computer, run `ohand status --read` with an unprotected app open on the paired iPhone.
It checks for a complete list of screen elements without printing their contents, taking a picture or sending input.
It uses the usual background connection, starting one if needed. The cable and the runner only get a connection check.

To check **one tap**, open Calculator yourself. Leave an unfinished calculation alone.
Only if the display is already at zero with nothing in progress, run `ohand status --try-seven` in a terminal.
Type `y` and press Return to agree. Return alone skips the tap. This works only with the saved iPhone.
It needs no agent, invitation, AI login, microphone or screen sharing.

The address, port, pairing file and any explicitly chosen proxy must match the saved settings.
Using an [automatic proxy](../guides/proxy.md) does not count as a change.

The check uses the [built-in Calculator keypad](../../src/cli/presets/calc.json) and the
[display identifier](../cli.md#read-the-screen). It needs the full keypad, All Clear and a single zero display.
It never presses Clear. It presses 7 at most once and reports success only if the next reading shows 7
in the same app with the key still in place. A different layout can stop the check. If the result is uncertain,
check Calculator before doing anything else. It does not retry or undo the tap.

The result covers this computer and this connection only. It does not establish pairing on the iPhone alone,
a VPN running there or access over cellular data. Use [pairing and Tailscale](../start/connect.md#3-pair-for-tailscale)
on the computer first.

The exit code still describes the connection. `--read --json` adds `checks.screen` (`read`, `blocked`,
`unconfirmed`, `unchecked` or `needs_network_pairing`) and `checks.input` (`unchecked`).
`--try-seven` is interactive and cannot be combined with `--json` or `--read`.
Both optional checks were tested with a pretend iPhone only.

## What the computer requests

These requests can happen while connecting, **before the question about tapping**. They also apply to plain
`ohand status` on a paired iPhone. If the developer image is already mounted, both steps are skipped.

1. If the computer lacks a valid cached copy of the image, trust cache or manifest, it
   [downloads those files](../../src/developer_image.rs) from a [public mirror](../start/connect.md#2-check-the-cable-connection-optional)
   and checks their hashes. The file requests use fixed addresses.
2. If the iPhone has no saved signature for this image, the computer [asks Apple to sign it](../../src/image_restore.rs)
   using the image manifest and the iPhone's chip ID.

Separately, the background connection follows the usual [update setting](../cli.md#new-versions).
The screen check and tap send no screen contents to the mirror, Apple or an agent.

## JSON

| Field | Type | Meaning |
| --- | --- | --- |
| `connected` | boolean | Whether there is a connection. The iPhone can still be locked |
| `way` | string or null | `direct`, `relay` ([slower](#through-a-relay)), `proxy`, `cable` or `runner` |
| `online` | boolean or null | What Tailscale on this computer says about the iPhone. `false` also when no device has the saved address |
| `locked` | boolean or null | |
| `battery` | integer or null | In percent |
| `charging` | boolean or null | |
| `developer_mode`, `developer_image` | boolean or null | `true` when it is on, and when the image is mounted |
| `paired` | boolean or null | Whether the iPhone accepted the pairing |
| `reason` | object or null | `code` from the list below, and a `message` for people |
| `next` | string or null | What to do. Several steps have numbers, and the easy ones come first |
| `last_failure` | object or null | With a connection: the `code` of the last failure of the commands, and `at` in seconds since 1970. Only for the iPhone saved with `ohand use`. Failures of `ohand serve` are not in there |
| `shortcut` | object or null | `null` when [the shortcut on the iPhone](../access.md#from-the-iphone) is off. Otherwise `works`, and `why_not` when it cannot take control |
| `ask` | object or null | The same for the shortcut that [asks by voice](../guides/ask-by-voice.md) |
| `new_version` | string or null | A [newer version](../cli.md#new-versions) of `ohand`, when one is known and `ohand update` is not off. plain `status` does not ask for it |

`way` and `online` come from the `tailscale` command on this computer. Without it they are `null`.

### Through a relay

When Tailscale finds no direct way between the computer and the iPhone, everything goes through a relay server and is
slower. It may help to put the iPhone on the same Wi-Fi as the computer, or to let
[UDP of Tailscale](https://tailscale.com/docs/reference/faq/firewall-ports) through the firewall.

After 10 seconds without a word from the iPhone, a command checks the route in Tailscale on this computer.
If it goes through a relay, the first such command gives a tip on standard error, including during `ohand setup`.
With `--json`, standard output still holds only the result. Commands sharing the same background connection or
`ohand serve` session get the tip only once. A new session can give it again. `ohand wait --guide --focus`
keeps standard error free for the ready signal and leaves the tip for the next slow command.

## Causes

| Code | What it means | What to do |
| --- | --- | --- |
| `no_tailscale` | Tailscale is not running on this computer. | Turn on Tailscale on this computer and try again. |
| `not_in_tailnet` | No device in your tailnet has the saved address. It may have changed. | 1. Open the Tailscale app on the iPhone and read its address, which starts with 100. 2. Save it on this computer with `ohand use`. |
| `iphone_offline` | Tailscale says that the iPhone is offline. It is one of these, and nobody can tell which from here: it is asleep, it is off, it has no network, or its Tailscale is off. | 1. Press the side button of the iPhone briefly once and unlock it. 2. Open the Tailscale app on the iPhone and turn it on if it is off. 3. Connect the iPhone to Wi-Fi. |
| `connection_refused` | The connection was refused. It is one of these, and nobody can tell which from here: the iPhone is on cellular data, it was restarted and not unlocked yet, or another device has the saved address now. | 1. Unlock the iPhone. 2. Connect it to Wi-Fi. 3. Open the Tailscale app on the iPhone, read its address, and save it on this computer with `ohand use` if it changed. |
| `no_answer` | The iPhone did not answer in time. It is one of these, and nobody can tell which from here: it is asleep, off or without a network, its Tailscale is off, or its address changed. | 1. Press the side button of the iPhone briefly once and unlock it. 2. Open the Tailscale app on the iPhone and turn it on if it is off. 3. Read the address of the iPhone there, and save it on this computer with `ohand use` if it changed. |
| `no_network` | This computer has no network. | Connect this computer to a network and try again. |
| `connection_lost` | There was a connection, and it broke. | Ask again in a few seconds, because ohand connects again by itself. |
| `proxy_failed` | The proxy did not connect to the iPhone. | Check that the proxy runs and allows connections to the iPhone. |
| `tunnel_blocked` | The first connection worked, but not the second one, for the tunnel. A firewall or a proxy may be on the way, or the iPhone fell asleep in between. | 1. Unlock the iPhone and try again. 2. If this stays so, run `ohand serve` on another computer in your tailnet. |
| `other_device` | Whatever answered did not prove that it is your iPhone. Another device may have the saved address now. | 1. Open the Tailscale app on the iPhone and read its address. 2. If it changed, save it on this computer with `ohand use`, and do not pair again because of this. |
| `pairing_refused` | The iPhone refused this pairing. | Only if you removed the pairing on the iPhone, pair again with `ohand pair`. |
| `pairing_file` | The pairing file is missing, damaged, too old, or open to other users. | Do what the message says about the pairing file. |
| `developer_mode_off` | Developer Mode is off on the iPhone. | Turn on Developer Mode in Settings > Privacy & Security on the iPhone. |
| `locked` | The iPhone is locked. | Unlock the iPhone, because ohand never does. |
| `ios_asks_location` | iOS asks something about the location. | Answer it on the iPhone, because ohand never does, and nothing can be shown or pressed until then. |
| `ios_asks` | iOS asks something. | Answer it on the iPhone, because ohand never does, and nothing can be shown or pressed until then. |
| `apps_silent` | The iPhone answers, but not when it is asked to open an app. | Restart the iPhone and unlock it once, which helped the one time that this was seen. |
| `developer_image` | The developer services of the iPhone did not start. | 1. Keep the iPhone unlocked and try again. 2. If this stays so, restart the iPhone and unlock it. |
| `no_developer_image` | This computer did not get the developer image, or Apple's signature for it, from the internet. | Check that this computer is on the internet and try again. |
| `preparing` | The developer services are being started, as after every restart. | Keep the iPhone unlocked and ask again in a minute. |
| `connecting` | The connection is being made. | Ask again in a few seconds. |
| `in_use` | Another request is running. | Wait until it is done, and ask again. |
| `other_ohand` | Another ohand on this computer has the iPhone. | Stop the other one, for example `ohand serve`, and try again. |
| `no_cable` | No iPhone was saved, and there is not exactly one on the cable. | Connect one iPhone by cable, or save one with `ohand use`. |
| `unknown` | Nobody can tell why. The message says which step failed. | Do what the message says, or run `ohand stop` and then `ohand status --verbose` to see the last step. |
