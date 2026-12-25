# `ohand status`

It says whether the iPhone can be controlled, and if not, why and what to do. It never shows an address.

```
$ ohand status
ready (native)
Way: over Tailscale, direct
Locked: no
Battery: 83%, charging
Developer Mode: on
Developer image: mounted
Last failure: 2 hours ago. The iPhone did not answer in time. It may be asleep, off, or without a network.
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

**How it was tested:** only with a pretend iPhone and a stand-in for the `tailscale` command. Whether a real iPhone tells
its battery this way is not checked yet.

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
| `next` | string or null | One thing to do |
| `last_failure` | object or null | With a connection: the `code` of the last failure of the commands, and `at` in seconds since 1970. Only for the iPhone saved with `ohand use`. Failures of `ohand serve` are not in there |
| `shortcut` | object or null | `null` when [the shortcut on the iPhone](../access.md#from-the-iphone) is off. Otherwise `works`, and `why_not` when it cannot take control |
| `ask` | object or null | The same for the shortcut that [asks by voice](../guides/ask-by-voice.md) |
| `new_version` | string or null | A [newer version](../cli.md#new-versions) of `ohand`, when one is known and `ohand update` is not off. `status` does not ask for it |

`way` and `online` come from the `tailscale` command on this computer. Without it they are `null`.

### Through a relay

When Tailscale finds no direct way between the computer and the iPhone, everything goes through a relay server and is
slower. It may help to put the iPhone on the same Wi-Fi as the computer, or to let
[UDP of Tailscale](https://tailscale.com/docs/reference/faq/firewall-ports) through the firewall.

A command that waits 10 seconds without a word from the iPhone asks Tailscale on this computer once, and says so if there is
a relay. With `--json` that goes to standard error too. `ohand setup` says it as well.

## Causes

| Code | What it means | What to do |
| --- | --- | --- |
| `no_tailscale` | Tailscale is not running on this computer. | Turn on Tailscale on this computer and try again. |
| `not_in_tailnet` | No device in your tailnet has the saved address. It may have changed. | Read the address in the Tailscale app of the iPhone and save it with `ohand use`. |
| `iphone_offline` | Tailscale says that the iPhone is offline. | Wake the iPhone and check in its Tailscale app that it is connected. |
| `connection_refused` | The iPhone refuses new connections. It does so on cellular data, and maybe also after a restart until it was unlocked. | Connect the iPhone to Wi-Fi, unlock it once and try again. |
| `no_answer` | The iPhone did not answer in time. It may be asleep, off, or without a network. | Wake the iPhone, unlock it and try again. |
| `connection_lost` | There was a connection, and it broke. | Run any command to connect again. |
| `proxy_failed` | The proxy did not connect to the iPhone. | Check that the proxy runs and allows connections to the iPhone. |
| `tunnel_blocked` | The first connection worked, but not the second one, for the tunnel. Often a firewall or a proxy is on the way. | Allow it there, or run `ohand serve` on another computer in your tailnet. |
| `other_device` | Whatever answered did not prove that it is your iPhone. | Check the saved address, and do not pair again because of this. |
| `pairing_refused` | The iPhone refused this pairing. | Only if you removed the pairing on the iPhone, pair again with `ohand pair`. |
| `pairing_file` | The pairing file is missing, damaged, too old, or open to other users. | Do what the message says about the pairing file. |
| `developer_mode_off` | Developer Mode is off on the iPhone. | Turn on Developer Mode in Settings > Privacy & Security on the iPhone. |
| `locked` | The iPhone is locked. | Ask the owner to unlock it, because ohand never does. |
| `ios_asks_location` | iOS asks something about the location. | Answer it on the iPhone, because ohand never does, and nothing can be shown or pressed until then. |
| `ios_asks` | iOS asks something. | Answer it on the iPhone, because ohand never does, and nothing can be shown or pressed until then. |
| `apps_silent` | The iPhone answers, but not when it is asked to open an app. | Ask the owner to restart the iPhone and unlock it once, which helped the one time that this was seen. |
| `developer_image` | The developer services of the iPhone did not start. | Keep the iPhone unlocked and try again, and restart it if that does not help. |
| `preparing` | The developer services are being started, as after every restart. | Keep the iPhone unlocked and ask again in a minute. |
| `connecting` | The connection is being made. | Ask again in a few seconds. |
| `in_use` | Another request is running, or another ohand has the iPhone. | Wait until it is done, or stop it. |
| `no_cable` | No iPhone was saved, and there is not exactly one on the cable. | Connect one iPhone by cable, or save one with `ohand use`. |
| `unknown` | Nobody can tell why. The message says which step failed. | Do what the message says, or run `ohand stop` and then `ohand status --verbose` to see the last step. |
