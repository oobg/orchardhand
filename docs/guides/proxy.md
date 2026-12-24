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

`OHAND_PROXY` works too. This needs no root and no `usbmuxd`.

- The proxy must be an IP address of this computer, such as `127.0.0.1`. Names are refused.
- The iPhone must be given by its Tailscale IPv4 address.
- A proxy that asks for a login is not supported.
- When the proxy fails, `ohand` stops with an error. It never connects directly.
- `ohand` cannot tell whether the proxy belongs to Tailscale. Only give it one that you started.
- Only connections to the iPhone use the proxy. If the iPhone has no developer image, it is still downloaded over the normal internet connection.

`ohand serve` does not start in userspace mode, because it only listens on a Tailscale interface.

The pairing file is a key to the iPhone. Whoever runs the cloud computer could copy it.

Not tried yet with a real iPhone.
