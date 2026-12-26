# Safety

**Whoever can run `ohand` with your pairing file can use every app on the unlocked iPhone.** The commands have no login
and no approval step. The MCP server has both.

## Who can control the iPhone

| Way | Who |
| --- | --- |
| Without a runner | Computers paired with the iPhone, and anyone with a file made by `ohand pair` |
| Through `ohand serve`, the MCP server | [Agents that you invited or approved](access.md) |
| Through a [runner](guides/runner.md) | **Everyone who can reach the address it listens on** |

- `ohand` checks at every connection over the network that the iPhone is the one you paired. Tried with one
  iPhone (iOS 27.2.1) over Tailscale: it connects after a new pairing, and a file with another key or without one is
  refused.
- Treat the pairing file like a password. Do not put it in a repository or a shared folder.
- Run an agent on another computer or as another user than `ohand serve`. Otherwise it can invite itself.
- **When the agent has a pairing of its own,** as after `ohand pair --for-agent`, the rules of `ohand` are on its computer.
  Protected apps, `ohand take` and the activity log then only prevent mistakes. They cannot stop an agent that
  wants to get around them. What stops it for sure is on the iPhone: turn off Tailscale there, or remove the pairing.
  Where you can, run `ohand serve` as another user or in another container, and give the agent only its MCP server. That
  helps only if the agent has no administrator rights there.
- Bind a runner only to the iPhone's Tailscale address, and let only your computer reach its ports. Tailscale encrypts the
  way there but does not stop other programs on that computer.
- Never open a runner to the internet, also not through Tailscale Funnel.

## Before an agent uses it

- **Text on the screen is not trustworthy.** A message or web page can contain instructions for your agent. Confirm
  messages, payments, deletions and account changes yourself.
- **Taps can hit the wrong thing.** `ohand` checks which app is in front, but a tap at a point cannot tell when
  Control Center covers the app ([#17](https://github.com/oobg/orchardhand/issues/17)). A
  [tap by name](cli.md#tap-by-name) reads the screen right before, and is refused then. On a real iPhone, that reading
  was seen to show Control Center once.
- **Screenshots show everything**, including notification banners. Turn off previews for private apps.
- To stop your agents, run [`ohand take`](access.md#take-control). It stops the running input and refuses every command that
  uses the iPhone until `ohand give`, except `ohand key lock`. It cannot stop a command that already runs through a runner.
  A [shortcut on the iPhone](access.md#from-the-iphone) can take control too, but that was not tried on a real one.
- To stop the wireless connection, turn off Tailscale on the iPhone. A cable or the same Wi-Fi may still work. A restart
  stops everything until you unlock the iPhone. An input that has gone out cannot be taken back.

## Blocked apps and approvals

| Way | Blocked apps | Approval |
| --- | --- | --- |
| Commands | [The same list as the server](cli.md#the-owners-rules). A program that runs as your user can change it. Not through a runner | None |
| MCP server | [Protected apps](access.md#protected-apps). Agents cannot look or act while one is in front, with the exceptions below | Once for each agent |
| Rust module, single inputs | `Control::keeping_out` | `Control::asking_first` is asked before every input |
| Rust module, [batches](guides/batches.md) | `keep_out` | A `Gate` is asked before every step |

**Something of a protected app can still show, and a tap can reach one:**

- Its notifications show over other apps.
- When you open the app switcher on the iPhone yourself, `ohand` only notices it when it reads the screen as text. That
  text is not given out while apps are protected.
- A video of it that plays in a small window over another app probably shows in pictures. This was not tried on a real
  iPhone yet.
- An app that shows only for a moment while the screen is read as text can be missed. Its text can be in the answer then.
- Up to 3 taps of a [batch](serve.md#several-steps-at-once) can reach an app that suddenly comes to the front.

[Some commands](cli.md) were tried on a real iPhone, and the MCP server once, for a short test. The rest was only tried
with a pretend one. On a real iPhone, the MCP server can see and control every app that is not protected.

## What others can see

| When | What leaves your computer |
| --- | --- |
| The developer image is missing on the iPhone and has no copy on the computer | A download from GitHub. A file with another SHA-256 is not used |
| The iPhone has no saved signature for the image | A request to Apple with the iPhone's chip identifier. **It is not encrypted**, so your network can see the identifier |
| Once a day while `ohand` is in use, until `ohand update off` | A question to GitHub for the [newest version](cli.md#new-versions). It does not say which one you have |
| You install a new version with `ohand update` | Downloads from GitHub |
| Pairing without a cable | The name `orchardhand` and this computer's address, to every device on the same Wi-Fi |
| `ohand pair --for-agent` | The iPhone's Tailscale address and the messages of the pairing, encrypted, to the one agent that has your text. Use a computer that you trust, because the pairing goes through it |
| An app without an invitation asks the MCP server for a login, and its ID is a web address | A request to that address, before you approve the app. Only to public addresses |
| Using the MCP server | Screen contents and inputs, to the agent. With `--insecure-http`, only Tailscale encrypts them on the way |
| Making a certificate with `tailscale cert`, which `ohand serve` does not need | The names of the computer and of your tailnet, in public logs for good |
| Using a runner | Screen contents and inputs over HTTP. Only Tailscale encrypts them on the way |

`ohand` does not ask before it downloads the image or requests a signature. It never asks for an Apple account, a
password or a passcode. Only [`ohand login`](cli.md#passwords) gets a password, from 1Password, for an app that you allowed.
**Every agent that may see the screen can see it afterwards**, when the app shows it.

The details and test results behind this page are in [Access and authentication](security.md).
