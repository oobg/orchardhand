# Login and access control

Every agent needs your approval before it can use `ohand serve`. There is no option to turn this off.

> **Do not run an agent as the same user on the computer that runs `ohand serve`.** It could run the commands below
> and approve itself. Use another computer or another user account.

## Connect an agent

1. Add the address that `ohand serve` prints to the agent. The agent opens an approval page in a browser.
2. Check the app name, where it returns to, and the permissions. Untick what it does not need.
3. Run `ohand connect` on the computer that runs `ohand serve`, and enter the code on the page.

The code has 6 digits, works once and lasts 5 minutes. After 3 wrong codes in a row, pairing is blocked for 1 minute,
and the block doubles each time, up to 24 hours. Restarting does not reset it. A correct code does.
While a code is valid, any device in your tailnet can cause this block by entering wrong ones.

Open the approval page on a computer, not on the iPhone that agents control. An agent that sees its screen could read
the code.

An app that registers itself can choose any name, and the page says so. "Published by" appears only when the app is
identified by an address on that website.

| Permission | Allows |
| --- | --- |
| See the screen (`iphone.read`) | status, screenshot |
| Control (`iphone.control`) | tap, scroll, type, open apps |

Tapping, scrolling and typing need a screenshot first, so an agent with only the control permission can only open apps.
To change permissions, disconnect the agent and connect it again.

## Commands

They work on local files, so nothing on the network, including MCP, can use them. They take effect without a restart.

```sh
ohand connect                        # show a code
ohand connections                    # list agents and their IDs
ohand disconnect <ID>                # or --all; refused from the next request
ohand pause                          # stays paused after a restart
ohand resume
ohand protected list
ohand protected add com.example.bank
ohand protected remove com.example.bank
ohand trust-captures on              # see "When the front app is unknown"; off by default
ohand activity                       # what agents did
```

`pause` and `disconnect` also stop a running action within about 0.1 seconds. The agent gets `not_sent` if nothing had
reached the iPhone, and `unknown` if something may have.

## Protected apps

While a protected app is in front, agents cannot look, tap, type or open anything. `iphone_open_app` refuses to open
one. The list starts with common password, sign-in, banking and payment apps, Apple Wallet and Settings. Check it
and add your own.

- **If `ohand` cannot tell which app is in front, it blocks.** This happens when Developer Mode is off.
- A tap on an icon or a link can still bring a protected app to the front. Agents are then blocked, and you have to
  leave the app yourself.
- The front app is checked right before an action. While typing it is checked again about every 2 seconds.
- Control Center is not detected. An agent has to look for it in the screenshot.
- A notification from a protected app is still visible while another app is in front.

### When the front app is unknown

`ohand trust-captures on` allows inputs anyway. **Protected apps are then not blocked, including banking and payment
apps.** Only turn it on if you accept that.

- Each input must name a screenshot less than 30 seconds old, and each screenshot works for one input.
- The agent also needs the permission to see the screen.
- A locked iPhone still gets no input.
- `ohand connections`, `ohand activity`, `ohand status` and the agent's `iphone_status` show that it is on. Inputs sent
  this way are marked `app not checked` in the activity log.

Changing it opens a new connection to the iPhone, which iOS may refuse on cellular data.

## Activity log

It records the time, the agent, the tool and the result. It never records screen contents, typed text, coordinates,
tokens or codes. It keeps up to about 2 MB and drops the oldest entries.

## Where it is stored

| System | Folder |
| --- | --- |
| macOS | `~/Library/Application Support/orchardhand` |
| Linux | `~/.local/share/orchardhand` |
| Windows | `%LOCALAPPDATA%\orchardhand` |

`OHAND_STATE_DIR` changes the folder. Set it for both the server and the commands.

Only your user can open the folder. Tokens and codes are stored as hashes. A 6-digit code can be guessed from its hash,
so while a code is valid the folder permissions are what protects it. If `state.json` is damaged, `ohand` refuses
everything until you delete it.

## HTTPS

Without a certificate the server uses HTTP inside Tailscale's encryption. The MCP specification requires HTTPS for
login, so some agents may refuse. To use HTTPS:

```sh
tailscale cert my-mac.example.ts.net
ohand serve --allow-host my-mac.example.ts.net \
  --tls-cert my-mac.example.ts.net.crt --tls-key my-mac.example.ts.net.key
```

Agents must then use the name, not the IP address. Restart the server after you renew the certificate.

## For client developers

- OAuth 2.1 authorization code with PKCE S256, for public clients only.
- Client ID Metadata Documents and dynamic client registration both work.
- Redirect URIs must match exactly and be `https://` or loopback. Only the port of a loopback URI may differ. This
  includes `localhost`, which RFC 8252 does not, because current MCP clients register it without a port. Custom schemes
  such as `myapp://` are refused.
- Access tokens last 1 hour and work only for the address they were issued for. Refresh tokens last 30 days and change
  on every use. Using an old one again ends the connection.
