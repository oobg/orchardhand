# Connect through a local proxy

Without root, for example in a cloud agent's computer, Tailscale runs in [userspace mode](https://tailscale.com/docs/concepts/userspace-networking). It adds no network interface and offers a SOCKS5 or HTTP proxy instead:

```sh
tailscaled --tun=userspace-networking --socks5-server=127.0.0.1:1055
```

Give that proxy to `ohand`:

```sh
ohand --host <iphone Tailscale IP> --pairing-file iphone.plist --proxy 127.0.0.1:1055 status
```

For an HTTP proxy (`--outbound-http-proxy-listen`), put `http://` before the address: `--proxy http://127.0.0.1:1055`. It has to allow `CONNECT` to port 49152 and to a second port that the iPhone picks for each connection.

To save it for the [commands](../cli.md), add `--proxy` to `ohand use`. `ohand devices` shows it. `OHAND_PROXY` works too. It is then used for that address until you run `ohand use` with `--direct`. This needs no root and no `usbmuxd`.

- The proxy must be an IP address of this computer, such as `127.0.0.1`, unless you [trust another one](#a-proxy-on-another-computer). Names are refused.
- The iPhone must be given by its Tailscale IPv4 address.
- A proxy that asks for a login is not supported.
- When the proxy fails, `ohand` stops with an error. It never connects directly.
- `ohand` cannot tell whether the proxy belongs to Tailscale. Only give it one that you started.
- Only connections to the iPhone use the proxy. If the iPhone has no developer image, it is still downloaded over the normal internet connection.

`ohand serve` does not start in userspace mode, because it only listens on a Tailscale interface.

If it fails, `ohand status --verbose` shows how far it got.

If the proxy closes the second connection, use [a host running `ohand serve`](cloud-agent.md#rules-for-way-1)
and connect the agent to that host over Tailscale.

## A proxy on another computer

Some cloud computers reach Tailscale only through a proxy next to them. If you trust whoever runs it, say so:

```sh
ohand --host <iphone Tailscale IP> --pairing-file iphone.plist \
  --proxy http://<private-proxy-ip>:3128 --proxy-trusted status
```

Replace the placeholder with a private IPv4 address. Public addresses and names are refused.
`--proxy-trusted` applies to a command-line `--proxy`. `ohand use` saves that choice with the proxy.

Use only a proxy you trust with connection metadata such as the destination, ports and timing.
Keep the host and iPhone on your private Tailscale network.

## The pairing file

Keep the pairing file on a trusted host and review [cloud access](cloud-agent.md) before pairing a VM.
Check both connections before relying on a proxy for remote use.
