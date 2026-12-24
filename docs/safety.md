# Safety

**Only you decide what `ohand` may do, by deciding who can run it.** Today there is no login, no approval step and no
list of blocked apps, neither for the commands nor for the MCP server. Whoever can run `ohand` with your pairing file
can use every app on the unlocked iPhone.

## Who can control the iPhone

| Way | Who |
| --- | --- |
| Without a runner | Computers paired with the iPhone, and anyone with a file made by `ohand pair` |
| Through `ohand serve`, the [MCP server](serve.md) (Korean) | **Every device on your Tailscale network that can reach its port**, `7717` by default |
| Through a [runner](guides/runner.md) | **Everyone who can reach the address it listens on** |

- Treat the pairing file like a password. Do not put it in a repository or a shared folder.
- Let only the device your agent runs on reach the server, with your Tailscale access rules.
- Bind a runner only to the iPhone's Tailscale address, and let only your computer reach its ports. Tailscale encrypts the
  way there but does not stop other programs on that computer.
- Never open a runner to the internet, also not through Tailscale Funnel.

## Before an agent uses it

- **Text on the screen is not trustworthy.** A message or web page can contain instructions for your agent. Confirm
  messages, payments, deletions and account changes yourself.
- **Taps can hit the wrong thing.** The commands and the server do not check which app is in front. The
  [Rust module](guides/open-connection.md) does, but it cannot tell when Control Center covers the app
  ([#17](https://github.com/oobg/orchardhand/issues/17)).
- **Screenshots show everything**, including notification banners. Turn off previews for private apps.
- To stop the wireless connection, turn off Tailscale on the iPhone. A cable or the same Wi-Fi may still work. A restart
  stops everything until you unlock the iPhone. An input that has gone out cannot be taken back.

## Blocked apps and approvals

The commands and the MCP server have neither. In the Rust module, a [batch](guides/batches.md) takes a list of apps to
leave alone (`keep_out`) and a `Gate` that is asked before every step, for example to wait for your approval. Both
were only tried with a pretend iPhone, and single inputs have neither.

Login and approval are planned for the MCP server ([#18](https://github.com/oobg/orchardhand/issues/18)).

## What others can see

| When | What leaves your computer |
| --- | --- |
| The developer image is missing on the iPhone and has no copy on the computer | A download from GitHub. A file with another SHA-256 is not used |
| The iPhone has no saved signature for the image | A request to Apple with the iPhone's chip identifier. **It is not encrypted**, so your network can see the identifier |
| Using the MCP server | Screen contents and inputs over HTTP. Only Tailscale encrypts them on the way |
| Using a runner | Screen contents and inputs over HTTP. Only Tailscale encrypts them on the way |

`ohand` does not ask before it downloads the image or requests a signature. It never asks for an Apple account, a
password or a passcode.

The details and test results behind this page are in [Access and authentication](security.md) (Korean).
