# Login and access control

Every agent needs your approval before it can use `ohand serve`. There is no option to turn this off.

> **Do not run an agent as the same user on the computer that runs `ohand serve`.** It could run the commands below
> and approve itself. While the server runs, any program of the same user can also use the iPhone without approval,
> because its commands look like yours. Use another computer or another user account.

## Connect an agent

1. Add the address that `ohand serve` prints to the agent. The agent opens a page in a browser with a 6-digit number.
2. On the computer that runs `ohand serve`, run `ohand approve <number>`.
3. Check what it shows: the app, where it returns to, the device that opened the page, and the permissions. Answer `y`.

The page then continues by itself. The number is valid for 10 minutes. It is not a secret: only the page that shows it
can continue. **Approve only a number from a page that you opened yourself.** Someone else can open a page on their
device and ask you to approve its number.

Nobody checks the app's name, and any app can choose any name. Look at the app ID and the return address. Letters that
are easy to mistake for Latin ones are shown as `�`.

One device can have 10 pages and 10 new registrations open within 10 minutes. After that it has to wait.
`ohand disconnect --all` closes all open pages at once.
Over plain HTTP, `ohand` cannot tell whether a browser really shows a page, so hidden ones count too.

| Permission | Allows |
| --- | --- |
| See the screen (`iphone.read`) | status, screenshot, reading the screen as text, short names, waiting for `app.changed` |
| Control (`iphone.control`) | tap, scroll, type, open apps |

Every connected agent may [wait](reference/events.md#wait-and-hooks) until control changes hands or the connection is lost.

Tapping, scrolling and typing need a screenshot first, and a tap by name needs both permissions. So an agent with only the control permission can only open apps.

`ohand approve <number> --only see` or `--only control` gives only one of them. To change permissions, disconnect the
agent and connect it again. Renewing a token always returns all the permissions you approved, even if the app asks for
fewer.

## Commands

They work on local files, so nothing on the network, including MCP, can use them. They take effect without a restart.

```sh
ohand approve 123456                 # allow or refuse the agent whose page shows this number
ohand connections                    # list agents and their IDs
ohand disconnect <ID>                # or --all, which also ends logins that are going on
ohand take                           # take control, see below
ohand give                           # return it to the agents
ohand shortcut on                    # take control from the iPhone, see below; off by default
ohand view                           # watch the iPhone in a browser, see below
ohand view --close                   # close every open page
ohand protected list
ohand protected add com.example.bank
ohand protected remove com.example.bank
ohand hook add control.taken -- <program>  # run a program when it happens
ohand activity                       # what agents did, and commands while the server runs
```

`take` and `disconnect` also stop a running action within about 0.1 seconds. The agent gets `not_sent` if nothing had
reached the iPhone, and `unknown` if something may have.

## Take control

`ohand take` gives the iPhone to you, like cancelling every job of a printer.

1. New requests are refused.
2. Everything that waits is dropped. The agents get `not_sent` with the reason `taken_over`.
3. The running input stops, and its finger or key is lifted. Part of it may have arrived.
4. `ohand` closes its keyboard, because the iPhone may not show its own while that is connected.

The command then says whether the iPhone confirmed the lift. If it did not, look at the screen: something may still be
pressed. The same goes when `ohand` was killed during an input. `ohand take` keeps failing like this, also after a
restart, until one of these happens:

- The same process reaches the iPhone again and lifts it. `ohand` tries that by itself.
- You look at the iPhone itself and run `ohand take --checked`, which says that nothing is pressed. If it still fails, end
  the process with `ohand stop` or by stopping the server, and run it again.

**Only the person who has the iPhone can clear this.** Agents: do not run `ohand take --checked`, ask the owner. The
[activity log](#activity-log) records it as `control.checked`.

If you cannot see the screen, restart the iPhone before you run it. That a restart lets go of everything is not tested on
a real iPhone.

You keep control after a restart, until `ohand give`.

`ohand give` sends nothing that was dropped. Pictures from before no longer count, so agents have to look at the screen
again first. An agent that may not see the screen can open apps right away. Agents cannot return control themselves,
there is no tool for it. They can wait for it with `iphone_wait_event`, also while you have control.

### From the iPhone

> **Not tried on a real iPhone yet.** Do not rely on it. `ohand take` works without it.

A shortcut can take control. It cannot return it, and its key opens nothing else.

1. On the computer, protect the Shortcuts app. Otherwise an agent could read or change the shortcut:
   `ohand protected add com.apple.shortcuts`
2. Run `ohand shortcut on`. It prints a key once. `ohand` stores only its hash.
3. In the Shortcuts app, make a new shortcut with the action **Get Contents of URL**:
   - URL: the address that `ohand serve` prints, with `/take` in place of `/mcp`
   - Method: POST
   - Header: `Authorization` with the value `Bearer <key>`
4. Add the action **Show Notification** with the contents of the URL.
5. Run it once and allow what it asks for, so that nothing asks when you are in a hurry. Then run `ohand give`.
6. Put it on the Action button if your iPhone has one, in Settings > Action Button > Shortcut. In Control Center, an
   input of the agent could press another control before you reach the shortcut.

**You have control only if the message says so.** If there is no message, run it again or use `ohand take`. Tailscale
has to be on, and `ohand serve` has to run.

Do not share the shortcut, because the key is in it. If someone else got it, run `ohand shortcut on` again for a new
key, or `ohand shortcut off`. With the key, someone in your tailnet can stop your agents, but nothing more.

**If control is taken again right after you gave it back, and it was not you, someone else has the key.** Run
`ohand shortcut off`. In `ohand activity`, `shortcut` stands where `owner` stands for this computer, and wrong keys are
counted as `wrong_key`.

While there is a key, the Shortcuts app stays protected.

## Watch in a browser

`ohand view` prints an address. Open it in a browser on the computer that runs `ohand serve`. The address works once and
for 2 minutes.

The page shows what agents do, what waits, and two buttons that take and return control. Requests of which nothing was
sent have a list of their own and are counted there. The red line around the screen
moves while an agent works. The page stores no pictures. The [activity log](#activity-log) works as before.

Screen readers hear when control, the connection or the reason for a missing picture changes, but not every pause of an
agent. If something may still be held down on the iPhone, the page says so and how to clear it, also after you gave
control back. This was not tried with a real screen reader yet.

> **Never let an agent use the browser that shows this page.** It could press **Give control back** itself.

- **A real iPhone has no picture on the page yet.** The actions and the buttons work. `--fake` shows a pretend one.
- A browser that cannot decode HEVC, such as Firefox, gets a new still picture every few seconds instead of video.
- The page is only on `127.0.0.1`. Other devices, including those in your tailnet, cannot open it.
- An open page works for 12 hours, or until you run `ohand view --close` or the server stops.
- **Protected apps are not on the page either**, because an agent on the same computer could see it. The same goes when the
  app in front is not clear, and after `ohand recents` until agents [get pictures again](serve.md). `ohand` looks at the
  app in front before and after each picture, so the picture is a little late and waits while an input runs.
- `ohand` cannot tell when you open the app switcher on the iPhone yourself. Then the page shows it.

## Protected apps

While a protected app is in front, agents cannot look, tap, type or open anything. `iphone_open_app` refuses to open
one. The list starts with common password, sign-in, banking and payment apps, Apple Wallet and Settings. Check it
and add your own.

**Shortcuts, Messages, Mail, App Store, Safari and Phone are not on the list.** Shortcuts can run actions of other
apps. Protect it if agents do not need it: `ohand protected add com.apple.shortcuts`.

- **If `ohand` cannot tell which app is in front, it blocks.** This happens when Developer Mode is off, so
  agents cannot control the iPhone then.
- A tap on an icon or a link can still bring a protected app to the front. Agents are then blocked, and you have to
  leave the app yourself.
- The front app is checked right before an action, and about every 0.5 seconds while typing. Adding an app to the list
  also stops an action that is running in it.
- Control Center is not detected. An agent has to look for it in the screenshot.
- A WebDriverAgent runner has no login and ignores this list. Do not leave one reachable while you use `ohand serve`.
- A notification from a protected app is still visible while another app is in front.

## Activity log

It records the time, the agent, the tool and the result. It never records screen contents, typed text, coordinates,
tokens or codes. A look or a refusal that repeats within 10 minutes is counted in one entry with the last time.

Logins, actions, and looks with refusals have a file of up to 1 MB each. When a file is full, every agent keeps its
latest entries in an equal share of half of it.

## Where it is stored

| System | Folder |
| --- | --- |
| macOS | `~/Library/Application Support/orchardhand` |
| Linux | `~/.local/share/orchardhand` |
| Windows | `%LOCALAPPDATA%\orchardhand` |

`OHAND_STATE_DIR` changes the folder. Set it for both the server and the commands.

Only your user can open the folder, and tokens are stored as hashes. `ohand` stops if someone else was given access to
the folder on macOS or Windows.

**If `state.json` cannot be read or is damaged, agents and commands can send no input.** Only `ohand key lock` still works.
`ohand take` fails then, and says what to do:

- After a run with `sudo`, the file may belong to root. Give it back with `sudo chown "$(id -un)" <file>`.
- Or delete it. That disconnects every agent and protects only the recommended apps. **Agents can use the iPhone again
  then,** so run `ohand take` first thing.

If another `ohand` keeps the files locked, for example because it was suspended with Ctrl-Z, commands give up after 3
seconds. When `ohand take` gives up like this, **you may not have control**. The message says so, and how to stop the agents.

## HTTPS

A real iPhone needs HTTPS. Tailscale encrypts plain HTTP between devices, but agents cannot tell whether they talk to
`ohand` or to another program that took its address while it was off.

`tailscale cert` makes the certificate. **It puts the name of this computer and of your tailnet in public logs, and they
stay there.** If the name should not be public, rename the computer in Tailscale first. HTTPS has to be
[turned on for the tailnet](https://tailscale.com/docs/how-to/set-up-https-certificates). Then run:

```sh
tailscale cert my-mac.example.ts.net
ohand serve --host <iPhone Tailscale IP> --pairing-file ~/iphone.plist --allow-host my-mac.example.ts.net \
  --tls-cert my-mac.example.ts.net.crt --tls-key my-mac.example.ts.net.key
```

- `ohand` does not start if others can read the key.
- Agents must use the name, not the IP address.
- The certificate lasts 90 days. Run `tailscale cert` again before that, and restart the server.
- `--insecure-http` serves a real iPhone without a certificate and accepts the risk above. `--fake` needs neither.

## For client developers

- OAuth 2.1 authorization code with PKCE S256, for public clients only.
- Client ID Metadata Documents and dynamic client registration both work.
- Redirect URIs must match exactly and be `https://` or loopback. Only the port of a loopback URI may differ. This
  includes `localhost`, which RFC 8252 does not, because current MCP clients register it without a port. Custom schemes
  such as `myapp://` are refused.
- Access tokens last 1 hour and work only for the address they were issued for. Refresh tokens last 30 days and change
  on every use. Using an old one again ends the connection.
