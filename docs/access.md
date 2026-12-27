# Login and access control

Every agent needs an invitation or your approval before it can use `ohand serve`. There is no option to turn this off.

> **Do not run an agent as the same user on the computer that runs `ohand serve`.** It could run the commands below
> and approve itself. While the server runs, any program of the same user can also use the iPhone without approval,
> because its commands look like yours. Use another computer or another user account.

## Invite an agent

1. On the computer that runs `ohand serve`, run `ohand invite`. It says what the agent may do.
2. Unlock the iPhone and press Return on the computer. `ohand` opens a page in Safari on the iPhone. If it is still
   locked, the page opens by itself after you unlock it.
3. Press **Invite an agent** there, then **Copy**.
4. Paste the text to your agent once. A login page can use the invitation before the agent connects.
   If the invitation was used, ask your agent whether it connected. Do not paste it again.
   The agent may still connect after you stop waiting. Check `ohand connections` before inviting again.

These ways lead to the same invitation:

- **If you talk to your agent on this computer:** type `c` and press Return. `ohand` copies the text here
  or prints it once if copying fails.
- **More ways:** type `h` to hear the next two.
- **By typing:** type `a`. Open the short address that you hear in Safari, and enter the 6 digits. `s` says the address
  letter by letter.
- **With the camera:** type `q` and scan the QR code. It is shown only then.
- **From another computer of yours:** the agent there can [ask by itself](#an-agent-on-another-computer-of-yours).
- **In a script:** `ohand invite --text` only prints the text. That also happens without a terminal.

The text has the address, the [certificate](#https) and an invitation, and tells the agent what to do. You do not have to
approve anything. The invitation lets in **one agent, once, within 10 minutes**.

- **Until then the text is a secret.** Whoever uses it first gets in.
- **A login is good for one iPhone.** After `ohand use` saves another one and `ohand serve` starts again, every agent needs
  a new invitation. The old logins count again when the server runs for the old iPhone.
- **An invitation that comes back ends the login it gave**, because two parties had it. Make a new one then.
- `ohand serve` says when an invitation is used or comes back. [Hooks](reference/events.md#wait-and-hooks) can tell you too.
- `ohand connections` shows the name of the invitation and the device that used it. Tailscale on this computer gives its
  name and owner. That is only for you to read: it allows nothing, and agents never get it. When Tailscale does not know
  the device or does not answer, `ohand` shows the address and says so. Behind a proxy, a subnet router or an exit node
  it cannot tell which device it is, and says that too.
- `ohand serve` names the device in the terminal when an invitation is used. Without a terminal it writes only the
  address, so that no names are in the log.
- `ohand invite --only see` or `--only control` gives only one of the [permissions](#connect-an-agent-without-an-invitation).
- `ohand invite --name <name>` sets the name in `ohand connections` and the activity log.
- Each agent has a short number for `ohand disconnect`. It keeps that number, and no other agent ever gets it. The ID
  works too. `ohand` says the name of the agent before it disconnects it.
- `ohand disconnect --all` also ends invitations that nobody has used.
- An app that opens a login page by itself can use the invitation there: choose **I have an invitation**. The browser and
  the app both need the certificate for that. The page shows which app asks, where the login goes and what it allows.
  Only continue on a page that you opened yourself. It takes the invitation only from the device that opened it.

The activity log says when an invitation was made and used, but never contains the invitation.

### The page on the iPhone

- **Other agents stay connected but cannot see or use the iPhone until the invitation is used or ends.**
  They can resume even before the new agent finishes connecting. If you [took control](#take-control)
  separately, they stay paused. Giving control back lets all connected agents resume.
  It cannot restore an expired invitation.
- Only the iPhone that `ohand serve` uses gets an answer, over Tailscale, at the port after the one for agents.
- Opening the page uses nothing up. The digits are good for 5 minutes and one invitation, and 5 wrong tries end them.
- If you correct the digits, wait for any request in progress to finish. If the page asks you to try again,
  check the six digits and choose **Invite an agent**. If it cannot confirm the invitation, do not paste it.
  Ask your agent whether it connected.
- Safari says "Not Secure", because the page uses plain HTTP. Tailscale encrypts the way to the computer.
- If **Copy** fails, follow the manual copy instructions only while the page shows the invitation.
  If you already sent it, ask your agent whether it connected. Do not paste it again.
- The text stays on the iPhone's clipboard until you copy something else. It is worth nothing once it was used.
- `ohand` opens the page only when no protected app is open. The terminal tells you if the page does not reply.

### An agent on another computer of yours

The agent asks, and you allow it on the iPhone. Nobody has to carry a text to that computer.

1. Run `ohand invite` and open the page on the iPhone, as above. Keep the page open.
2. Tell the agent to open the address under **More**, such as `http://my-mac:7719`. It says how to ask.
3. The page shows the computer's name, its owner and a number. The terminal says the name and the number too. Press
   **Allow** only if the agent shows the same number.

- **Being your computer allows nothing.** Only your button does. The agent then gets the usual invitation.
- Only a Mac, Windows or Linux computer that Tailscale lists as yours can ask. A tagged device, someone else's device, the computer that runs
  `ohand serve`, and a subnet router or exit node cannot. They need the text.
- Nobody can ask while the page is not open. One request waits at a time, for two minutes after the agent was last
  heard. If the same computer asks again before you allowed it, its new request takes the place of the old one. Three
  requests can come for each `ohand invite`. A computer that you refused cannot ask again until the next one.
- When another request takes the place of one, the buttons wait a second, and each request has another number.
- If the agent does not connect after you allowed it, run `ohand invite` again.
- It uses the port two after the one for agents. If your access rules in Tailscale do not allow that port, use the text.

## Connect an agent without an invitation

1. If the server uses its own certificate, [give it to the agent](#give-an-agent-the-certificate-without-an-invitation).
2. Add the address that `ohand serve` prints to the agent. The agent opens a page in a browser with a 6-digit number.
3. On the computer that runs `ohand serve`, run `ohand approve <number>`.
4. Check what it shows: the app, where it returns to, the device that opened the page, and the permissions. Answer `y`.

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
| See the screen (`iphone.read`) | status, screenshot, reading the screen as text, short names, waiting for `screen.state`, `app.changed`, `screen.changed`, `orientation.changed` and `phone.locked` |
| Control (`iphone.control`) | tap, scroll, type, open apps |

Every connected agent may [wait](reference/events.md#wait-and-hooks) until control changes hands or the connection is lost.

A tap at a point needs a screenshot first. A tap by name, and a scroll or a text without a screenshot, need both permissions. So an agent with only the control permission can only open apps.

`ohand approve <number> --only see` or `--only control` gives only one of them. To change permissions, disconnect the
agent and connect it again. Renewing a token always returns all the permissions you approved, even if the app asks for
fewer.

## Commands

They work on local files, so nothing on the network, including MCP, can use them. They take effect without a restart.

```sh
ohand invite                         # let one agent in; --text only prints the text for it
ohand certificate                    # show the address and the certificate's fingerprint
ohand approve 123456                 # allow or refuse the agent whose page shows this number
ohand connections                    # list agents with their numbers and IDs
ohand disconnect 1                   # by number or ID
ohand disconnect --all               # end all agent connections on this server
ohand take                           # take control, see below
ohand give                           # return it to the agents
ohand shortcut on                    # take control from the iPhone, see below; off by default
ohand ask on --copy                  # ask from the iPhone by voice; off by default
ohand ask allow 1                    # let this agent get such requests, or deny
ohand view                           # watch the iPhone in a browser, see below
ohand view --close                   # close every open page
ohand protected list
ohand protected add com.example.bank
ohand protected remove com.example.bank
ohand protected guide com.apple.Preferences  # agents may open Settings, see below
ohand links list                     # links that agents may have an app open, see below
ohand links allow com.example.notes notes-example
ohand links remove com.example.notes notes-example
ohand hook add control.taken -- <program>  # run a program when it happens
ohand activity                       # what agents did, and commands while the server runs
```

`ohand disconnect --all` ends every agent connection on this server, including those for other iPhones.
The total includes only connections. Even if it shows zero, the command cancels pending logins and unused invitations.

During an action, the server checks permissions about every 100 ms. After `take` or `disconnect`, stopping the action
and releasing a finger or key can take longer. `disconnect` does not confirm release.
The agent gets `not_sent` if nothing was sent to the iPhone and `unknown` if something may have been sent.

## Take control

`ohand take` gives the iPhone to you, like cancelling every job of a printer.

**It counts for agents that use the iPhone through this computer.** One that was paired with
[`ohand pair --for-agent`](guides/cloud-agent.md) connects by itself, and `ohand take` here does not reach it. To stop that one,
turn off Tailscale on the iPhone.

1. New requests are refused.
2. Everything that waits is dropped. The agents get `not_sent` with the reason `taken_over`.
3. `ohand` tries to stop the running input and lift the finger or key. Part of the input may have arrived.
4. `ohand` closes its keyboard, because the iPhone may not show its own while that is connected.

The command then says whether the iPhone confirmed the lift. If it did not, restart the iPhone, or look at its screen:
something may still be pressed. The same goes when `ohand` was killed during an input. `ohand take` keeps failing like this, also after a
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

> **Not tried with a real iPhone, VoiceOver or the Shortcuts app.** Do not rely on it. `ohand take` works without it.

A shortcut can take control. It cannot return it, and its key opens nothing else.

1. On the computer, protect the Shortcuts app. Otherwise an agent could read or change the shortcut:
   `ohand protected add com.apple.shortcuts`
2. Run `ohand shortcut on`. It prints a key once. `ohand` stores only its hash.
3. In the Shortcuts app, make a new shortcut with the action **Get Contents of URL**:
   - URL: the one that `ohand shortcut on` names, such as `http://100.64.0.1:7718/take`. `ohand serve` has to run, and
     prints it too. The port is the one after the port for agents
   - Method: POST
   - Header: `Authorization` with the value `Bearer <key>`
4. Add **Speak Text**. Select the entire result of **Get Contents of URL** as the text. Never select the address or the key.
   If you also want **Show Notification**, put it after speech finishes and select the same result.
5. Run it once and allow what it asks for, so that nothing asks when you are in a hurry. Listen to the end before you
   decide whether to run `ohand give`.
6. Put it on the Action button if your iPhone has one, in Settings > Action Button > Shortcut. In Control Center, an
   input of the agent could press another control before you reach the shortcut.

**Listen past “You have control.”** The reply is in English. Tailscale has to be on, and `ohand serve` has to run.

- “Nothing is held down” confirms the release. The last action may still have arrived.
- If a finger or key may still be held down, or the last action may not have stopped, you have control but still need to
  [check the iPhone](#take-control). Do not run `ohand give` yet.
- If the reply says you do not or may not have control, or you hear an error, silence or only part of the reply,
  assume agents may still be working. Run `ohand take` on the computer.

This address has no HTTPS, because the iPhone does not trust the certificate that `ohand` makes. It answers only to the
Tailscale address of your iPhone, and Tailscale encrypts the way there.

**The message counts only while `ohand status` says `Shortcut on the iPhone: can take control`.** Otherwise another
program on the computer may answer at this address. That is so when `ohand serve` does not run, when another program has
the port, when `ohand serve` uses port 65535, and when it only has an IPv6 address. `ohand status` and
`ohand shortcut on` say why, and `ohand shortcut on` names no address then.

If Tailscale runs in userspace mode on the computer, or there is a proxy in front of it, the request may seem to come from
another address and be refused. That follows from the code and was not tried.

Do not share the shortcut, because the key is in it. If someone else got it, run `ohand shortcut on` again for a new
key, or `ohand shortcut off`. With the key, someone in your tailnet can stop your agents, but nothing more.

**If control is taken again right after you gave it back, and it was not you, someone else has the key.** Run
`ohand shortcut off`. In `ohand activity`, `shortcut` stands where `owner` stands for this computer, and wrong keys are
counted as `wrong_key`.

While there is a key, the Shortcuts app stays protected.

### Ask by voice

Another shortcut can [send what you say](guides/ask-by-voice.md), with a key of its own. With this key, someone can:

- take control
- run your presets that have no step that asks you and need no text
- send a text to the agents that you allowed for this
- hear the status and the last answer

It cannot return control, approve anything or read the screen. Only your iPhone gets an answer there, so a copied key is of no
use on another device. `ohand` cannot tell who speaks: whoever can start the shortcut on your iPhone can do all of this.
Whether that works while the iPhone is locked was not tried. The key is in the address, so an error message of the shortcut
may show it. That was not tried either.

If you no longer want it, or someone else uses the iPhone, run `ohand ask off`. That also drops what waits, stops a preset that
was started by voice, and allows no agent any more. `ohand ask allow` asks you at the terminal.

The Shortcuts app stays protected while there is a key. In `ohand activity`, `voice` stands for these requests, without
what was said.

## Watch in a browser

`ohand view` prints an address. Open it in a browser on the computer that runs `ohand serve`. The address works once and
for 2 minutes. The page opens with activity and the buttons to take and return control. To see the picture, choose
**Start viewing**. Anyone who can see this browser can see the screen, including the keyboard, the lock screen and
notification banners, even from protected apps. The page gets no microphone audio. Starting the picture gives agents
no new permissions.

**Stop viewing** is the first button while viewing. The page moves keyboard focus there and announces the viewing
state. Press **Esc** with the page in focus to stop. This clears the picture on this page. Activity stays open and
agents can keep working. To stop agents too, choose **Take control**.

| Where you are | How to stop | Limit |
| --- | --- | --- |
| In another app on the computer | Run `ohand view --close` in a terminal to close every owner page and cancel unused addresses. | This leaves agents running. Esc only works inside the page. |
| In another app on the iPhone | Use the [shortcut](#from-the-iphone) on the Action button if you set it up. Or run `ohand take` on the computer. | Taking control stops viewing and agents through this server. The shortcut requires the server and a connection. Check its reply. It cannot stop independently paired agents. |

Changing apps on the iPhone can show the next app. Changing apps on the computer may leave the browser visible.
When the browser reports the tab hidden, the picture stops. It also stops when you take control, when the page loses
its stream or when the iPhone connection breaks. Only activity reconnects automatically. Choose **Start viewing** again
after reconnecting, returning control, reloading or coming back to a hidden tab. Pictures already seen cannot be recalled.

The page shows what agents do and what waits. Requests of which nothing was
sent have a list of their own and are counted there. The red line around the screen
moves while an agent works. The page stores no pictures. The [activity log](#activity-log) works as before.

The page is in Korean when that is the language of the computer that runs `ohand serve`, and in English otherwise. A few
reasons why one of your own commands was not sent are only in English.

Screen readers hear when control changes, when the iPhone is out of reach for 10 seconds or back, and why there is no
picture if that stays so for 3 seconds. When it is back, they hear that once. They do not hear every pause of an agent. If
something may still be held down on the iPhone, the page says so and how to clear it, also when you did not take control,
and after you gave it back. This was not tried with a real screen reader yet.

Nothing is shown only by a color or by something that moves:

| What you see | The same as text | The same as sound |
| --- | --- | --- |
| The red line moves: an agent works | The title of the page says who, and the list below **Now** says what | `ohand events --speak` tells what an agent did, about a second after it ended |
| The red line stands still: a question to you | The title, and the question with its buttons | The page moves to the question, so a screen reader reads it. `ohand serve` does not ask anything yet |
| No red line: nobody works, or you have control | The title of the page | The page and `ohand events --speak`, only when control changes |
| The picture disappears | The header says screen viewing is off | The page announces the change and reports a lost connection to `ohand` after 3 seconds |
| A circle: where something was tapped, open while it is sent | The list says the part of the screen, such as "Tap, top left", and "Sending" or "Sent" | Not where. `ohand events --speak` says "An agent tapped." |
| A red entry: not sent, only in part, or unclear | The entry says that, and why when it is known | `ohand events --speak`, about a second later and without the reason |
| A green entry: you took or gave control | The entry says that | The page and `ohand events --speak`, at once |
| A pale button: it does nothing now | The title says who has control | A screen reader says that it is not available |

The page does not say each time that an agent begins or pauses, because that would never end. For that, let
`ohand events --speak` run. It also says when a command waits for your answer
[in the terminal](reference/events.md#questions).

In the terminal, colors only repeat what the words say. The one exception is the QR code of an invitation: `a` tells the
same address, and `c` copies the invitation. On the iPhone, `ohand` shows nothing of its own while an agent works.

> **Never let an agent use the browser that shows this page.** It could press **Give control back** itself.

- Earlier video playback was tried in Chrome and Safari on a Mac with one iPhone 13 Pro Max. The start and stop
  controls were tested with simulated replies only. No real iPhone or screen reader was used for those checks.
  `--fake` shows a pretend iPhone.
- When the iPhone cannot be reached, the page says [why and what to do](reference/status.md#causes). It never shows an
  address.
- Watching uses battery and data even while no agent works. Other pages and agent inputs can use the same screen stream.
  Stopping this view does not close those connections.
- While you have control, the iPhone sends no picture, and the page gets nothing that came before and was not sent yet.
- A browser that cannot decode HEVC, such as Firefox, shows no picture of a real iPhone. Of the pretend one, it gets a
  still picture every few seconds.
- The page is only on `127.0.0.1`. Other devices, including those in your tailnet, cannot open it.
- An open page works for 12 hours, or until you run `ohand view --close` or the server stops.
- **Protected apps are not on the page either**, because an agent on the same computer could see it. The same goes when the
  app in front is not clear, and after `ohand recents` until agents [get pictures again](serve.md).
- **Run `ohand take` before you type a password by hand.** Otherwise the page can show it, with the keyboard and the keys
  that you press.
- Notifications of a protected app can be on the page, as banners over other apps and on the lock screen.
- **While an [`ohand login`](cli.md#passwords) runs, the page has no picture**, and for about 2 seconds afterwards. From then on
  it leaves out pictures that do not say when they were made, and says so.
- **While you protect any app, the picture is about 2 to 3 seconds late.** An iPhone can take 2 seconds to tell that
  another app is in front, so `ohand` waits that long before it shows a picture. Without protected apps it does not wait.
  After another app came to the front, its picture starts about 3 seconds later than that.
- `ohand` cannot tell when you open the app switcher on the iPhone yourself. Then the page shows it.

The viewing rules above come from the owner requirements and this repository's local page, handover and screen
stream. The server tests use a pretend iPhone. Run `node --test tests/view.mjs` for delayed replies and decoder output
in a simulated browser.

## Protected apps

While a protected app is in front, agents cannot look, tap, type or open anything. `iphone_open_app` refuses to open
one. The list starts with common password, sign-in, banking and payment apps, Apple Wallet and Settings. Check it
and add your own.

**Shortcuts, Messages, Mail, App Store, Safari and Phone are not on the list.** Shortcuts can run actions of other
apps. Protect it if agents do not need it: `ohand protected add com.apple.shortcuts`.

**Settings can be opened for you.** Agents can then open it, and read a part of it. You change the setting yourself. No
other protected app can be opened like this.

- **It is on from the start** when `ohand setup` connected your first iPhone and said so.
- **Otherwise it is off**, and an update does not turn it on. You do that with `ohand protected guide com.apple.Preferences`.
- `ohand protected add com.apple.Preferences` turns it off. Setup never turns it on again after that. `ohand protected list`
  shows how it is.

While it is on:

- **Run `ohand take` before you change something yourself**, or type something secret, such as a password. Agents can then
  do nothing until you run `ohand give`.
- **When you open Settings yourself, agents get nothing of it.** They can read, tap and scroll only after they opened it, or
  after you ran `ohand give` while it was in front. The commands and MCP follow the same rule.
- They can read it for 5 minutes after they opened it. To tap, to scroll or, over MCP, to leave it, they must have opened
  or read it in the last 30 seconds. When `ohand` sees that somebody types there, all of this ends at once. After `ohand give`,
  everything works for 5 minutes, but nothing is tapped or scrolled while you type. It also ends when you run `ohand take`.
- All of it ends as soon as `ohand` sees another app or the Home Screen in front, or the iPhone tells that you went there.
  Agents then have to open Settings again.
- **The iPhone does not always tell that.** Settings guidance uses the input listener for about 30 seconds after an agent
  opened Settings, tapped or scrolled there. It does not when an agent only reads after a longer break, or after
  `ohand give` until the first tap or scroll. If you go away then and open Settings again before `ohand` looks, the agent
  can still read, tap and scroll there until the 5 minutes are over. A separate [app wait](reference/events.md#what-the-iphone-tells)
  does not extend input coverage or authorize access. To be sure, run `ohand take` first.
- Agents can read the rows that `ohand` knows on six screens, such as Wi-Fi and General. They get a
  name that `ohand` has for each row, and whether a switch is on. They can tap five rows that only open another screen,
  and the way back, and only when all of the row is on the screen. The commands can also
  [wait for a switch](reference/events.md#one-element). Use [`wait --guide`](reference/events.md#a-new-change-in-settings)
  to continue only after a new change. It cannot tell who changed the switch.
- Agents can scroll with `ohand swipe up --screen` or `iphone_scroll` with `screen`. A swipe can only start on a
  known, fully visible row without a switch. Only text may overlap the starting point. If there is no such row
  or the screen has a slider, nothing is sent. So the screens of Wi-Fi and Display & Brightness do not scroll.
  If the screen has changed since the agent read it, nothing is sent either. The command reports the change.
  Over MCP, the agent can also see the known rows on the new screen. This was only tried with a pretend iPhone.
- They get no picture. Your account, passcode, networks and devices are left out, and of any other screen only the
  way back is there.
- While you type there, they can tap and scroll nothing, not even the way back.
- `ohand` reads the screen right before it taps or scrolls. If you go to another screen in the very moment between the
  two, the finger can land on that one, also on a switch. `ohand take` prevents that.
- When an agent over MCP may not leave Settings any more, you leave it yourself.
- The rows were seen on iOS 27.2.1 in Korean. With another version, fewer of them may be there.
- Before going back to an older version, run `ohand protected add com.apple.Preferences` with the current
  version and check that it succeeded. Keep the guide off while using the older version. Older readers
  can reject the rules while it is on. Enabling it again with the current version starts a new grant.
  An earlier guided wait cannot resume.

### Links

An agent can have an app open a link, such as `notes-example://open`. This is the same for the commands and over MCP.

- From the start only a search in Maps is allowed. For everything else you allow one kind of link in one app:
  `ohand links allow com.example.notes notes-example`. The kind is what is before the colon.
- **That allows every link of this kind in this app.** Some do something at once, and the iPhone does not ask first.
- `allow` asks you a question at a terminal, and only a typed `yes` counts. It counts for all connected agents, and for the
  commands here. Taking it back needs no question, and stops a batch that has begun before its link goes out.
- Links that call, write, pay, install, run a shortcut or change a setting cannot be allowed, as far as `ohand` knows them.
  Web addresses cannot either, and browsers get no link.
- Known links that sign in are refused. `ohand` cannot know all of them, so think of what the app does with its links.
- A protected app gets no link, also not Settings after `ohand protected guide`.
- When a link is refused, the agent hears that you can allow it and with which command. It does not hear what else you allow.
- The list is in a file of its own, `app-links.json`. If it is damaged, no link is opened, `ohand links list` says so, and
  everything else goes on. An older version of `ohand` does not know the file and opens no links.

### When the app in front is not known

- **If `ohand` cannot tell which app is in front, it blocks.** This happens when Developer Mode is off, so
  agents cannot control the iPhone then.
- A tap on an icon or a link can still bring a protected app to the front. Agents are then blocked, and you have to
  leave the app yourself.
- The front app is checked right before an action, and about every 0.5 seconds while typing. Adding an app to the list
  also stops an action that is running in it.
- A tap at a point does not notice Control Center, so an agent has to look for it in the screenshot. A tap by name is
  refused when it covers the app.
- A WebDriverAgent runner has no login and ignores this list. Do not leave one reachable while you use `ohand serve`.
- A notification from a protected app is still visible while another app is in front.

## Activity log

It records the time, the agent, the tool and the result. It never records screen contents, typed text, coordinates,
tokens or codes. A look or a refusal that repeats within 10 minutes is counted in one entry with the last time.

Logins, actions, and looks with refusals have a file of up to 1 MB each. When a file is full, every agent keeps its
latest entries in an equal share of half of it.

When the server cannot write to the log, it keeps up to 200 logins and 200 actions in memory. They are written with their
own times as soon as it can write again. `log.incomplete` says how many more there were. They are lost.
Entries that wait are only in memory, so they are lost if the server ends before it can write again.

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
Run `ohand take` first, because it works then too and you keep control. It cannot tell whether everything has stopped, so
look at the iPhone. Then repair the file, and run `ohand give`:

- After a run with `sudo`, the file may belong to root. Give it back with `sudo chown "$(id -un)" <file>`.
- Or delete it. That disconnects every agent and protects only the recommended apps. **Without `ohand take` before, agents
  can use the iPhone after that.**

If another `ohand` keeps the files locked, for example because it was suspended with Ctrl-Z, `ohand take` works all the
same. Other commands give up after 3 seconds, also `ohand give`. End that process first. If you take control again while
`ohand give` still waits or is suspended, you keep it, and `ohand give` says so.

For this, `ohand take` makes a file in the folder `taken`. Only `ohand give` deletes it. A server from an older version does not
know these files, so restart it after an update.

## HTTPS

Tailscale encrypts the way between devices, but without HTTPS agents cannot tell whether they talk to `ohand` or to
another program that took its address while it was off. A proxy in between could also read tokens and pictures.

So `ohand serve` makes its own certificate the first time. Nothing is published, and nothing has to be renewed.

- **Agents trust one certificate of `ohand`, which is valid for 20 years.** `ohand invite` gives it to them.
- With its key, `ohand` signs another certificate for the address of this computer and the names from `--allow-host`.
  That one lasts 90 days. `ohand` makes a new one after 30 days and at every start. Agents do not notice.
- **That certificate is good for addresses, names that end in `ts.net`, and the names from `--allow-host` at the first
  start.** Programs refuse it for any other name.
- `ohand` does not start if others can read the file with the key.

### If your address changes

`ohand serve` stops when its Tailscale address is gone. At the next start, it signs a certificate for the new address.
Agents keep the certificate they trust, but need the new address and a new invitation, because a login is good for one
address only. The server also accepts the names from `--allow-host`, and those can stay the same.

### If you add a name later

Names that end in `ts.net` need nothing. For another name, `ohand serve` stops and prints the command that makes a new
certificate, with all the names:

```sh
ohand certificate replace --allow-host my-mac.example.com
```

This disconnects every agent, as below. `--allow-host` replaces the earlier names, so repeat the ones you keep. A name
that a running server uses cannot be left out.

### If someone may have copied the key

```sh
ohand certificate replace
```

This makes a new key and disconnects every agent. A running server uses it at once and needs no restart. Then
[invite](#invite-an-agent) every agent again. An agent that still trusts the old certificate refuses the new one, but it
could be tricked by whoever has the old key. **Tell it to delete the old certificate.**

### Give an agent the certificate without an invitation

```sh
ohand certificate                    # address, fingerprint and end date
ohand certificate save ohand-ca.pem  # the certificate itself, which is not a secret
```

**Hand it over yourself.** An agent must not download it from the server's address without a check, because it would
then trust whoever answers there. If the agent already has a certificate, compare the fingerprint.

The agent uses it for this address only, and never turns the check off:

| Program | How |
| --- | --- |
| curl | `--cacert ohand-ca.pem`, never `-k`. On Windows also `--ssl-revoke-best-effort`, because the certificate names no list of revoked ones |
| Python | `ssl.create_default_context(cafile="ohand-ca.pem")` |
| Node.js | `NODE_EXTRA_CA_CERTS=ohand-ca.pem`. That process then accepts it for every address |

Do not add it to the certificates that a whole computer trusts. Whoever has the key could then pose as any website there.

### Use a public certificate

Apps that cannot be given a certificate need one that everyone accepts. `tailscale cert` makes one. On a Mac, the command
may only be inside the app, as `/Applications/Tailscale.app/Contents/MacOS/Tailscale`. **It puts the
name of this computer and of your tailnet in public logs, and they stay there.** If the name should not be public, rename
the computer in Tailscale first. HTTPS has to be
[turned on for the tailnet](https://tailscale.com/docs/how-to/set-up-https-certificates). Then run:

```sh
tailscale cert my-mac.example.ts.net
ohand serve --host <iPhone Tailscale IP> --pairing-file ~/iphone.plist --allow-host my-mac.example.ts.net \
  --tls-cert my-mac.example.ts.net.crt --tls-key my-mac.example.ts.net.key
```

- Agents must use the name, not the IP address.
- It lasts 90 days. Run `tailscale cert` again before that, and restart the server.

`--insecure-http` serves without any certificate and accepts the risk above.

## For client developers

- OAuth 2.1 authorization code with PKCE S256, for public clients only.
- Client ID Metadata Documents and dynamic client registration both work.
- Redirect URIs must match exactly and be `https://` or loopback. Only the port of a loopback URI may differ. This
  includes `localhost`, which RFC 8252 does not, because current MCP clients register it without a port. Custom schemes
  such as `myapp://` are refused.
- An invitation is exchanged at `/token` with the grant type `urn:ietf:params:oauth:grant-type:pre-authorized_code` and
  the parameter `pre-authorized_code`. `client_id` can be any name without spaces. Use the same one for refreshing.
- Access tokens last 1 hour and work only for the address they were issued for. Refresh tokens last 30 days and change
  on every use. Using an old one again ends the connection.
