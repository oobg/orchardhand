# Connect an iPhone by hand

`ohand setup` does this for you, as [First start](first-start.md) says. This page is for when it gets stuck, or when you
want a cable or a proxy. Pair once over Wi-Fi, and the iPhone works over Tailscale. You need no cable, so you can skip step 2.

## 1. Turn on Developer Mode

On the iPhone, open Settings > Privacy & Security > Developer Mode and turn it on. The iPhone restarts.

If the entry is missing, connect the iPhone by cable, unlock it and run:

```sh
ohand pair --show-developer-mode
```

It asks the iPhone to show the entry and changes nothing else. You turn Developer Mode on yourself. If the iPhone asks
whether to trust this computer, choose Trust. Not checked: if the entry then appears on a new iPhone
([#66](https://github.com/oobg/orchardhand/issues/66)).

## 2. Check the cable connection (optional)

Connect one iPhone, unlock it and run:

```sh
ohand status
```

`Connected from this computer.` means the iPhone answered. No input was sent.

The first command after a restart takes longer. It mounts Apple's developer disk image, which iOS removes at every
restart. If the computer has no copy, `ohand` downloads it from
[a public mirror](https://github.com/doronz88/DeveloperDiskImage) and checks its SHA-256. The mirror is not Apple's, and
we found no evidence that Apple allows it. Keep the iPhone unlocked meanwhile.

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

This worked with one iPhone (iOS 27.2.1) and a Mac. To pair over the cable instead, add `--cable` and allow the request if the
iPhone shows one.

**Anyone with this file can control the iPhone**, so keep it private. `pair`
never overwrites a file.

The file also holds the iPhone's public key. `ohand` checks it at every connection over the network and sends nothing
else until it matches. **Files made before this check are refused**, so pair again to a new file.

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

Restoring the image after a restart has worked once on a real iPhone. The iPhone 18 family needs another image format,
which `ohand` does not support.

Next: [first commands](first-commands.md).
