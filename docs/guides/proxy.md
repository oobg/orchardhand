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

**Behind some HTTP proxies the second connection ends when its encryption starts.** In one cloud computer, the proxy opened it, and then nothing that `ohand` sent arrived. Usual HTTPS to the same port did. Why is not known. `ohand` then says that the second connection was closed, and does not try to get around it.

In that case, run [`ohand serve`](../access.md) on a computer in your tailnet that is always on, and connect the agent to that.

## A proxy on another computer

Some cloud computers reach Tailscale only through a proxy next to them. If you trust whoever runs it, say so:

```sh
ohand --host <iphone Tailscale IP> --pairing-file iphone.plist \
  --proxy http://192.168.0.1:3128 --proxy-trusted status
```

This accepts private IPv4 addresses only: `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `169.254.0.0/16` and `198.18.0.0/15`. Public addresses and names stay refused. It only counts for a `--proxy` on the command line, not for `OHAND_PROXY`. `ohand use` saves it together with that proxy.

| Whoever runs the proxy | |
| --- | --- |
| Sees | The iPhone's Tailscale address, the ports, and when and how much is sent. Also the first messages of a connection, which are not encrypted and can describe the iPhone |
| Does not see | Screens, taps, typed text and the pairing file, while you are connected to your iPhone. These are encrypted between `ohand` and the iPhone |
| Could do | End connections. They cannot pretend to be the iPhone, because `ohand` [checks its key](../safety.md) |

This comes from reading the code, not from a test.

## The pairing file

The pairing file is a key to the iPhone. Whoever runs the cloud computer could copy it.

Not tried yet up to the end with a real iPhone. Through one cloud proxy, the first connection reached it and the second one ended before anything arrived.
