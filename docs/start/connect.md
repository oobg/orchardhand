# Connect an iPhone by hand

Start with [guided setup](first-start.md) on a trusted host. Use this page if you need a cable,
a proxy or a separate pairing file. Pair once on the same Wi-Fi or by cable, then connect through Tailscale.

## 1. Turn on Developer Mode

On the iPhone, open Settings > Privacy & Security > Developer Mode and turn it on. The iPhone restarts.

If the entry is missing, connect the iPhone by cable, unlock it and run:

```sh
ohand pair --show-developer-mode
```

It asks the iPhone to show the entry and changes nothing else. You turn Developer Mode on yourself. If the iPhone asks
whether to trust this computer, choose Trust only on your own host.

## 2. Check the cable connection (optional)

Connect one iPhone, unlock it and run:

```sh
ohand status
```

`Connected from this computer.` means the iPhone answered. No input was sent.

The first command after a restart takes longer. It mounts Apple's developer disk image, which iOS removes at every
restart. If the host has no copy, `ohand` downloads it from a public mirror and checks the files.
Keep the iPhone unlocked.
See [what the host requests](../reference/status.md#what-the-computer-requests).

## 3. Pair for Tailscale

```sh
ohand pair ~/iphone.plist
```

1. Connect the iPhone to the same Wi-Fi as the computer. Only this step needs it.
2. Run the command. It waits for 5 minutes.
3. On the iPhone, open Settings > Privacy & Security > Developer Mode. In the list of other devices there, choose **Pair with
   orchardhand**, and confirm. The button was in English on a Korean iPhone too. If `orchardhand` is also in the list of paired
   devices, that is an old pairing. Leave it alone.
4. If the iPhone asks for its passcode, type it on the iPhone. `ohand` never asks for it.
5. Type the 6-digit code that the command prints. After a wrong code, choose **Pair with orchardhand** again to get a new
   one. Three wrong codes end it.

For cable pairing, add `--cable` and approve the request on your iPhone.
Store the pairing file privately. `ohand pair` never overwrites it.
If the file predates device identity checks, pair again using a new file.

Turn on Tailscale on both devices and use the iPhone's Tailscale address, or its name in Tailscale:

```sh
ohand use <iPhone Tailscale IP or name> --pairing-file ~/iphone.plist   # once, saves both
ohand status
```

## When it does not work

`ohand status` names the cause and one next step. [All causes](../reference/status.md#causes)

| What you see | What to do |
| --- | --- |
| `usbmuxd is not running` | Install the Apple Devices app on Windows, or `usbmuxd` on Linux |
| `no iPhone is connected by cable` | Connect it, or give `--host` and `--pairing-file` |
| `connect only one iPhone by cable` | Unplug the others |
| `orchardhand` is not in the list on the iPhone | Check that both are on the same Wi-Fi. Guest networks often keep devices apart. Otherwise use `--cable` |
| `turn on Developer Mode ...` | See step 1 |
| `The iPhone is locked. Unlock it to continue.` | Unlock it. `ohand` waits up to 10 minutes |
| `this pairing file was made before ...` | Pair again to a new file |
| `whatever answered is not the iPhone that was paired ...` | Check the address. Only if you erased the iPhone yourself, pair again. Otherwise something else answers in its place |
| `... before it proved that it is your iPhone` | Check the address and what is on the way to the iPhone. Do not pair again because of this |
| The **first** connection over Tailscale is refused | Put the iPhone on Wi-Fi. iOS refuses new connections on cellular data, even when Tailscale works |
| `the first connection worked, but ...` | Not the iPhone's Wi-Fi. The **second** connection, which goes to another port and is encrypted, did not work. Often a firewall or a proxy is on the way. See [proxies](../guides/proxy.md) |
| No connection after a restart | Unlock the iPhone once. Tailscale seems to come back only after that |

To tell these two apart, run `ohand status --verbose`. It fails at `connecting to port 49152` in the first case, and at a
later step with `the tunnel` in its name in the second.

Next: [first commands](first-commands.md).
