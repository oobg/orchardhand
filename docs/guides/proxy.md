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
- `--proxy` and `OHAND_PROXY` apply to the iPhone and the computer that helps with `pair --through`. Downloads use the computer's usual HTTP and HTTPS proxy settings.

`ohand serve` does not start in userspace mode, because it only listens on a Tailscale interface.

If it fails, `ohand status --verbose` shows how far it got.

If the proxy closes the second connection, use [a host running `ohand serve`](cloud-agent.md#rules-for-way-1)
and connect the agent to that host over Tailscale.

## Proxy settings in a VM

If your VM already has a local HTTP proxy into the tailnet, you can use it for pairing and later commands.

```sh
export HTTPS_PROXY=http://127.0.0.1:1055
ohand pair ~/orchardhand-iphone.plist --through -
```

Give the invitation on standard input. The proxy must allow HTTP `CONNECT` to the computer near the iPhone
(usually port 7718) and both iPhone ports. The computer still has to prove it owns the certificate in the
invitation. The iPhone has to prove its own key.

1. `--proxy`, `OHAND_PROXY` and a proxy saved for the iPhone take precedence, in that order.
2. Otherwise, `ohand` uses a direct Tailscale route when there is one. A failed connection never switches routes.
3. Without a direct route, `ohand` looks for `HTTPS_PROXY`, then `HTTP_PROXY`, then `ALL_PROXY`. Lowercase
   names work too. The first nonempty setting wins. Use a loopback IP and port with `http://` (the default here)
   or `socks5://`. A proxy that needs a login or TLS to the proxy itself is unsupported. Do not print proxy
   settings, which may contain passwords.

`NO_PROXY` or `no_proxy` excludes destinations from step 3. Use `*`, or a comma-separated list of IP addresses,
addresses with a port, or networks such as `100.64.0.0/10`. The computer and iPhone are checked separately.
The iPhone chooses its tunnel port after the first connection. If that port is excluded, `ohand` stops
before asking the proxy to connect to it. Excluding an address still requires a direct Tailscale route to it.

Keep these variables set for later connections. `ohand` never saves an automatic proxy or shows its address
in `ohand devices`, including with `--json`. Local commands such as `ohand point list` and `ohand zone list`
can read saved data even if the proxy is unusable. `ohand point set` needs a connection to read the screen.
Run `ohand stop` before changing the proxy of a running connection. A runner on a private network always
connects directly.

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
