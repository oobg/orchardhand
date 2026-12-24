# Commands

`ohand [OPTIONS] <COMMAND>`. `ohand --help` prints the same list.

## Options

They work before or after the command. Without any, `ohand` uses the iPhone on the USB cable.

| Option | Environment | Meaning |
| --- | --- | --- |
| `--host <IP>` | `OHAND_HOST` | Reach the iPhone at this address instead of over the cable. Needs `--pairing-file` |
| `--pairing-file <FILE>` | `OHAND_PAIRING_FILE` | File made by `ohand pair` |
| `--host-port <PORT>` | | Port on which the iPhone accepts paired computers. Default `49152` |
| `--proxy <[http://]IP:PORT>` | `OHAND_PROXY` | Reach the iPhone through this [SOCKS5 or HTTP proxy](../guides/proxy.md) on this computer. Needs `--host` |
| `--proxy-trusted` | none | Also accept a proxy at a [private address of another computer](../guides/proxy.md#a-proxy-on-another-computer) |
| `--runner <URL>` | `OHAND_RUNNER` | Use a [runner](../guides/runner.md), like `http://<iPhone>:8100`. Not together with `--host` |

`pair` uses the Wi-Fi, or the cable with `--cable`. `start` always uses the cable.

## Commands

"Tried" says where the command was tested. "Pretend" means a stand-in for the runner on the computer.

| Command | What it does | Tried without a runner | Tried with a runner |
| --- | --- | --- | --- |
| `status [--verbose]` | Checks that the iPhone can be controlled. `--verbose` shows every step of connecting, with its port and time | Real iPhone | Pretend |
| `screen --image <FILE>` | Saves the screen as a PNG. Replaces the file | Real iPhone | Pretend |
| `screen` | Prints the visible text and where it is | Not supported | Pretend |
| `tap <X> <Y>` | Taps a point, in fractions of the screen from 0 to 1 | Real iPhone | Pretend |
| `open <BUNDLE_ID>` | Brings an app to the front, like `com.apple.calculator` | Real iPhone | Not tried |
| `type <TEXT>` | Puts text into the focused field. Without a runner it replaces the clipboard and pastes | Real iPhone | Pretend |
| `lock` | Turns the screen off. Only you can unlock it | Real iPhone | Not supported |
| `pair <FILE> [--cable]` | Makes a pairing file over Wi-Fi with a 6-digit code, or over the cable. Refuses an existing file | Real iPhone | |
| `start <BUNDLE_ID>` | Starts an installed runner and stays connected until Ctrl-C | | Not tried |
| `serve` | Runs the [MCP server](../access.md) for agents until Ctrl-C. A real iPhone needs `--host` and `--pairing-file` | Pretend iPhone | Not tried |
| `approve`, `connections`, `disconnect`, `pause`, `resume`, `protected`, `activity` | [Manage the agents](../access.md#commands) of the server on this computer | No iPhone needed | |

`start` has two more options: `--bind <IP>`, the iPhone address on which the runner listens (default `127.0.0.1`), and
`--port <PORT>` (default `8100`).

`serve` listens only on this computer's Tailscale address. A real iPhone needs [HTTPS](../access.md#https) or
`--insecure-http`. The options:

| Option | Meaning |
| --- | --- |
| `--port <PORT>` | Default `7717`, and at least `1024` |
| `--address <IP>` | Which of this computer's Tailscale addresses to use, if not the first |
| `--allow-host <NAME>` | Another name that agents use for this computer, like its MagicDNS name. Can be repeated |
| `--fake` | Uses a pretend iPhone. Not together with `--runner` or `--host` |
| `--tls-cert <FILE>`, `--tls-key <FILE>` | Certificate and key for HTTPS. Both need `--allow-host` with the name in the certificate |
| `--insecure-http` | Serves a real iPhone without a certificate. An agent cannot tell then whether it talks to `ohand` or to another program on that address |

Without a runner, every command that uses the iPhone, even `status`, mounts the developer disk image when it is missing.
`pair` does not.

On macOS and Linux, only your user can read a new PNG or pairing file. On Windows the folder decides.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | The command was carried out. For inputs this does not mean that the app reacted |
| 1 | It failed. The reason is on standard error, after `error:` |
| 2 | Wrong arguments |

The three results `sent`, `not sent` and `unknown` belong to the [Rust module](results.md) and the MCP server. The commands
only print a message. `the iPhone may or may not have done this` means unknown: look at the screen before you try again.
