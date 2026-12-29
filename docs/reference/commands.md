# Commands

`ohand [OPTIONS] <COMMAND>`. `ohand --help` lists the commands with one line each, and `ohand help <COMMAND>` shows all options of one.

## Options

They work before or after the command. Without any, `ohand` uses the iPhone saved with `ohand use`. `status` and `lock` use the one on the USB cable when none is saved.

| Option | Environment | Meaning |
| --- | --- | --- |
| `--host <IP>` | `OHAND_HOST` | Reach the iPhone at this address instead of over the cable. Needs `--pairing-file` |
| `--pairing-file <FILE>` | `OHAND_PAIRING_FILE` | File made by `ohand pair` |
| `--host-port <PORT>` | | Port on which the iPhone accepts paired computers. Default `49152` |
| `--proxy <[http://]IP:PORT>` | `OHAND_PROXY` | Use this [SOCKS5 or HTTP proxy](../guides/proxy.md) on this computer with `pair --through`, `--host` or a saved iPhone |
| `--proxy-trusted` | none | Also accept a proxy at a [private address of another computer](../guides/proxy.md#a-proxy-on-another-computer) |
| `--runner <URL>` | `OHAND_RUNNER` | Use a [runner](../guides/runner.md), like `http://<iPhone>:8100`. Not together with `--host`, `--proxy`, `use` or `shell` |
| `--plain` | `OHAND_PLAIN=1` | Print [no columns](../cli.md#output-for-screen-readers), for screen readers |

Without a direct Tailscale route or a configured proxy, remote commands check
[`HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY` and `NO_PROXY`](../guides/proxy.md#proxy-settings-in-a-vm).
Local pairing uses Wi-Fi, or the cable with `--cable`. `start` always uses the cable.

## Commands

"Tried" says where the command was tested. "Pretend" means a stand-in for the runner on the computer.

| Command | What it does | Tried without a runner | Tried with a runner |
| --- | --- | --- | --- |
| `status [--verbose] [--json] [--read]` or `status --try-seven` | Checks the connection. Optionally [check screen reading or one tap](status.md#before-inviting-an-agent) | Real iPhone | Pretend |
| `setup [--pair-again]` | [Connects your iPhone](setup.md), one step at a time, and does only what is missing | Pretend iPhone | Not supported |
| `devices`, `use`, `screen`, [`check`](../check.md), `tap`, `choices`, `pick`, `swipe`, `pinch`, `rotate`, `key`, `type`, `home`, `back`, `recents`, `open`, `apps`, `events`, [`wait`](events.md#wait-and-hooks), `shell`, `run`, `runs`, [`point`](../cli.md#named-places), `alias`, `preset`, `do`, [`note`](../cli.md#notes-about-an-app), `stop` | [Control the iPhone from a terminal](../cli.md). Over Tailscale only, not over the cable | Real iPhone, [in part](../cli.md) | `screen`, `tap` and `type` with a pretend one |
| [`taps [--open APP] NAME... [--read or --image FILE]`](../cli.md#tap-several-buttons) | Find all buttons on one screen, tap their positions in order and optionally read the result | Pretend iPhone | Not supported |
| [`skill draft\|list\|show\|accept\|edit\|remove`](../cli.md#keep-a-task-that-worked) | Turns the steps of a task that worked into a draft, which the owner can make a preset | Pretend iPhone | Not supported |
| [`grid screen`, `grid tap <CELL>`, `grid swipe <FROM> <TO>`](../cli.md#a-grid-over-the-picture) | Tap and swipe by the cells of a grid, on screens that only a picture shows | Pretend iPhone | Not supported |
| [`zone set <NAME> <CELLS>`, `zone list`, `zone remove <NAME>`](../cli.md#zones) | Names a part of an app, so that `swipe up --in <NAME>` scrolls only there and `tap --name <TEXT> --in <NAME>` taps only there | Pretend iPhone | Not supported |
| [`login`, `vault allow`, `vault share`, `vault list`, `vault remove`](../cli.md#passwords) | Types a password from 1Password, only for an app and an entry that the owner allowed | Pretend iPhone | Not supported |
| [`slide --name <NAME> --to <PERCENT>`](../cli.md#move-a-slider) | Moves a slider and reads its value again | Pretend iPhone | Not supported |
| [`focus --name <NAME>`](../cli.md#labs) | Requests focus without pressing the element. Off by default | Real iPhone, [request only](../cli.md#labs) | Not supported |
| [`state [--json]`](state.md) | Says what `ohand` last knew about the screen, without asking the iPhone | Pretend iPhone | Not supported |
| [`listening [on\|off]`](../cli.md#output-for-screen-readers) | Shows or changes whether you listen to the screen, so that `--plain` and `--speak` are the default in a terminal | No iPhone needed | |
| [`history [clear\|off\|on]`](../cli.md#history) | Shows how the last commands ended and how long they took. `--limit` and `--json` change what it prints | No iPhone needed | Not noted |
| [`update [off\|on]`](../cli.md#new-versions) | Says whether there is a new version, and installs it when the owner answers so in a terminal | No iPhone needed | |
| [`stats [off\|on]`, `forget`](learned-times.md) | Shows how long each app, preset and named run usually takes on the saved iPhone, or deletes that | No iPhone needed | Not measured |
| `net tabs`, `net listen <TAB>`, `net show [REQUEST]`, `net report`, `net save <FILE>`, `net compare <BEFORE> [NOW]` | [What a Safari tab sends and receives](../network.md), without values. Over Tailscale only | Pretend iPhone | Not supported |
| `labs [on\|off <NAME>]` | Lists [features to try](../cli.md#labs) before they are finished. The list is empty for now | No iPhone needed | |
| `lock` | Turns the screen off. Only you can unlock it | Real iPhone | Not supported |
| `pair <FILE> [--cable]` | Makes a pairing file over Wi-Fi with a 6-digit code, or over the cable. Refuses an existing file | Real iPhone | |
| `pair --for-agent [--iphone <NAME>]` | For the owner, near the iPhone: helps an agent on another computer [to pair](../guides/cloud-agent.md#3-owner-decide-then-pair-the-iphone-with-the-vm). Keeps nothing, but use a computer that you trust. `--address` and `--port` say where the agent reaches this computer, the default port is `7718` | Pretend iPhone | Not supported |
| `pair <FILE> --through <TEXT>` | For the agent: pairs through that computer and connects once. The key is made here. `--through -` reads the text from standard input. Takes `--proxy` or [the VM's proxy settings](../guides/proxy.md#proxy-settings-in-a-vm) | Pretend iPhone | Not supported |
| `pair --show-developer-mode` | Asks the iPhone on the cable to [show Developer Mode](../start/connect.md#1-turn-on-developer-mode) in Settings. Does not turn it on | Pretend iPhone | Not needed |
| `start <BUNDLE_ID>` | Starts an installed runner and stays connected until Ctrl-C | | Not tried |
| `serve` | Runs the [MCP server](../access.md) for agents until Ctrl-C. It uses the iPhone from `ohand use`, or the one from `--host` and `--pairing-file` | Pretend iPhone, and a real one once | Not supported |
| `invite`, `certificate`, `approve`, `connections`, `disconnect`, `take`, `give`, `shortcut`, [`ask`](../guides/ask-by-voice.md), `view`, `protected`, `links`, [`hook`](events.md#wait-and-hooks), `activity` | [Manage the agents](../access.md#commands) of the server on this computer | No iPhone needed | |
| `help [COMMAND]`, `help agent`, `help results` | Shows examples, what an agent has to know, or all results and reasons. `help agent --all` has everything on one page, `--json` is for programs | No iPhone needed | |

`start` has two more options: `--bind <IP>`, the iPhone address on which the runner listens (default `127.0.0.1`), and
`--port <PORT>` (default `8100`).

`serve` listens only on this computer's Tailscale address, and makes its own certificate for
[HTTPS](../access.md#https). The options:

| Option | Meaning |
| --- | --- |
| `--port <PORT>` | Default `7717`, and at least `1024` |
| `--address <IP>` | Which of this computer's Tailscale addresses to use, if not the first |
| `--allow-host <NAME>` | Another name that agents use for this computer, like its MagicDNS name. Can be repeated |
| `--fake` | Uses a pretend iPhone. Not together with `--runner` or `--host` |
| `--tls-cert <FILE>`, `--tls-key <FILE>` | Another certificate and its key, for apps that cannot be given one. Both need `--allow-host` with the name in the certificate |
| `--insecure-http` | Serves without a certificate. An agent cannot tell then whether it talks to `ohand` or to another program on that address |

Without a runner, every command that connects to the iPhone, even `status`, mounts the developer disk image when it is missing.
`pair` does not.

On macOS and Linux, only your user can read a new PNG or pairing file. On Windows the folder decides.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | The command was carried out. For inputs this does not mean that the app reacted |
| 1 | It failed. The reason is on standard error, after `error:` |
| 2 | Wrong arguments |
| 3, 4, 5 | For inputs: nothing was sent, nobody knows, or only a part was sent. See [Results](../cli.md#results). For `wait`, 4 also means that nobody knows, or that the element left the screen. For `wait --guide`, 5 means the switch was already at the goal |
| 6 | For `wait`: the time ran out |
