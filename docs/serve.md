# MCP server and installation

`ohand serve` is a long-running MCP server that lets AI agents control the iPhone. It runs on macOS, Linux and Windows.

> Every agent needs an invitation or your approval. See [Login and access control](access.md) for connecting, permissions, protected
> apps and taking control.

## Start

```sh
ohand serve --fake                               # try it with a pretend iPhone
ohand pair ~/iphone.plist                        # once, on the same Wi-Fi
ohand use <iPhone Tailscale IP> --pairing-file ~/iphone.plist   # once
ohand serve
ohand invite                                     # in another terminal: a text for your agent
```

[`ohand setup`](reference/setup.md) does all of this step by step, also for a real iPhone.

The server says what you can do next, and last its address, such as `https://100.64.0.1:7717/mcp`. In a terminal it speaks
English or Korean, like the computer. [`ohand certificate`](access.md#https) shows the fingerprint of the certificate. Give the text from `ohand invite` to your agent.
It has the address, the certificate and an [invitation](access.md#invite-an-agent) that works once.

- The server makes its own [certificate](access.md#https) and renews it by itself. Apps that cannot be given one need
  `--tls-cert`.
- `--host` and `--pairing-file` use another iPhone than the saved one.
- `--allow-host my-mac.example.ts.net` also accepts this computer's MagicDNS name.
- The server reaches the iPhone over Tailscale only. The cable and the runner work with the other commands, not here.
- Your own commands go on working. They use the [connection of the server](cli.md#while-ohand-serve-runs) and wait in the
  same queue as the agents.
- **Starting the server connects to the iPhone at once and restores its developer image if it is missing.** While you
  have [control](access.md#take-control), it waits until you return it and an agent asks for something.
- It keeps the connection open and reconnects by itself. After the iPhone restarts, unlock it once.
- When the server detects a lost connection or replaces one that stopped answering, inputs still waiting from
  that connection return `not_sent`. Screen reads can continue on the new connection. A network change that
  keeps the connection open or goes unnoticed does not clear the queue.
- When there is no connection to the iPhone for 10 seconds, it says so once, with what you can do, and once when the iPhone is
  back. Before repeating an action, check whether it already worked. The iPhone may have acted before the connection broke.
  It waits 60 seconds while the connection is still open and only no answer comes, because the iPhone may sleep. How
  long a real iPhone stays silent then is not measured yet. An iPhone that is only being prepared, as after a restart, is
  not lost: the server speaks only if you have to do something, such as unlock it. [`control.lost`](reference/events.md#wait-and-hooks) can run a program then.
- On Windows the firewall can block incoming connections. Allowing them needs administrator rights.

## Check the connection from a home computer in a test

Can an agent find out just whether the iPhone is connected? Run this [test](../src/serve/tests/fixed_check.rs)
with a pretend iPhone and a server on loopback. It needs no pairing, invitation or external service.

```sh
cargo test --locked --lib serve::tests::fixed_check
```

The test models one command from [#166](https://github.com/oobg/orchardhand/issues/166). The caller sends
`{}`. The home computer calls `iphone_status` once with its own read permission. It returns only
`{"connected":true}` or `{"connected":false}`. A locked iPhone can still be connected. Extra arguments
give `{"error":"invalid_request"}` before a call. If the owner takes control, access ends or the check
times out after 15 seconds, the answer is `{"error":"unavailable"}`. The caller gets no screen details
or diagnostic text.

**This command exists only in the test.** Read permission also allows screenshots. Keep that credential
and the pairing file out of the caller's account. Before any real use, the owner would need to verify
that the caller can run only this command, with no shell or file access, and that the server and iPhone
communicate only over the tailnet. The test does not establish those conditions on a real computer.

## Who can connect

A request from an agent is checked in this order. The [owner's page](access.md#watch-in-a-browser) is separate: it
listens on `127.0.0.1`, and has no tools for agents.

1. **The address it arrives on.** The MCP server listens on one Tailscale address of this computer. It refuses `0.0.0.0`,
   `::`, LAN addresses and `127.0.0.1`, does not start without Tailscale, and stops about 15 seconds after the address
   is gone.
2. **The address it comes from.** Connections from outside the Tailscale ranges are closed before any HTTP is read. Only
   the range is checked, so another network that also uses 100.64.0.0/10 is not filtered here.
3. **Host and Origin.** Only the listening address and the names from `--allow-host` are accepted, with the right port.
   This stops malicious web pages.
4. **Login and permission.** See [Login and access control](access.md). `/take` accepts only the key of the shortcut, and
   that key works nowhere else. `/ask` has [its own key](access.md#ask-by-voice), and only the iPhone reaches it.

The server keeps at most 48 connections from one device and 96 in total. At the limit, it closes the oldest connection
that never had an accepted request, then the oldest idle one. Beyond these limits, up to 8 closing connections may take
at most a second to finish sending an answer. A connection that sends no complete request header within 30 seconds, or
no complete body within 15, is closed too.

When all of these are busy, up to 8 more connections are let in, at most 2 from one device. They do not work for agents.
So the [shortcut](access.md#from-the-iphone) can take control even then.

One agent can use 8 connections at a time, so that others on the same device get through. Further requests get
`503` until one is free. The answer says whether the agent has too many requests or its connection was closed to make
room for others.

Carriers and other VPNs use 100.64.0.0/10 too, so the network interface is checked as well. On Linux and Windows its
name must start with `tailscale`. On macOS it must also have a Tailscale IPv6 address. The server does not start if you
renamed the interface or turned off Tailscale's IPv6 on macOS. Userspace networking, which is common in containers, is
not supported.

## Tools

| Tool | What it does |
| --- | --- |
| `iphone_status` | says whether the iPhone can be controlled, [what would stop a task](#before-a-task-that-nobody-watches), and [what was last known about its screen](reference/state.md#for-agents). That is no capture |
| `iphone_names` | lists [short names](#short-names-and-presets) for apps, and presets |
| `iphone_screenshot` | takes a picture and gives it a number, the capture |
| `iphone_read_screen` | lists the [texts and buttons](cli.md#read-the-screen) on the screen. The lines have no numbers like `[e5]`, because no tool takes one. It is no capture. `"ids": true` works like `--ids`, and `outline` and `section` [like there](cli.md#section-by-section). `"sizes": true` adds the width and height of everything in points. `choices` gives a [short list](#short-lists), and `"summary": "en"` or `"ko"` [a few sentences](cli.md#in-a-few-sentences) for a user who does not see the screen |
| `iphone_tap` | taps, double-taps or presses for one second, at a point, [by name](#tap-by-name) or by a number from a [short list](#short-lists) |
| `iphone_scroll` | scrolls up or down by about a third of the screen, [with or without a picture](#scroll-without-a-picture) |
| `iphone_open_app` | opens an app by its bundle ID, exact name (also the one on the Home Screen, unless you protect the app) or short name, and with [a link](access.md#links) if you like |
| `iphone_enter_text` | types Korean, English, digits and symbols with a keyboard |
| `iphone_login` | types a [password from 1Password](#logins). Only agents that you allowed an entry have this tool |
| `iphone_draft_skill` | makes a [draft of a preset](cli.md#drafts-of-an-agent) from what the agent just did |
| `iphone_propose_note` | proposes a [note about an app](cli.md#notes-of-an-agent) that you have to accept |
| `iphone_batch` | does [several steps](#several-steps-at-once) in one request |
| `iphone_next_request`, `iphone_answer_request` | get what the user [asked for by voice](guides/ask-by-voice.md#for-agents), and answer. Only for agents that the user chose with `ohand ask allow` |
| `iphone_wait_event` | [waits until something happens](reference/events.md#wait-and-hooks), at most 45 seconds, also while you have control |

A tap at a point, and a scroll without `screen`, name the capture the agent decided on. It must be the agent's newest one, less than 60 seconds old,
and the same app must still be in front. Each capture is good for one input. Any input, also from another agent, and
`ohand take` make earlier captures invalid. A screenshot by another agent does not. Most actions answer with a new
capture. `"answer": "nothing"` skips it, which is faster when the agent does not need to look.

`iphone_open_app`, `iphone_tap`, `iphone_scroll`, `iphone_enter_text` and `iphone_batch` answer with what `answer` says: `"picture"` (the default), `"text"`,
`"choices"` (a [short list](#short-lists)) or `"nothing"`. The text is the one of `iphone_read_screen`, by the same rules and with the number of the screen, so a
[tap by name](#tap-by-name) or [a text](#type-without-a-picture) can follow without another request. It is read when the screen is still, or after a second.
When a tap, scroll or text brought another app to the front, the answer has no text and says so. A point still needs a capture.

`"small": true` on any action with a picture gives one with a third of the iPhone's width and height, not half. It is less
than half as much to send, which helps on a slow connection. Small text may be hard to read.

With protected apps, a picture only counts if nothing moved while it was taken, and is tried up to 3 times. So there is
none of a screen that keeps moving, such as a film. The answer then says why, and that the agent can try again. Text from the screen follows the same rule.
Of a screen that keeps moving it has what two readings in a row had in common, and says `changing_parts_left_out` when
something is missing. While nothing watches the screen, text is read twice and only what is the same is given, which is no
sure proof that nothing else was there.

Pictures have half the width and height of the screen, so that they arrive sooner. Positions are parts of the screen and
do not depend on that.

### Check a link or Settings access

Use `"check": true` only if the server lists `check` in the input schema of `iphone_open_app`.
Older servers may ignore the field and open the app.

```json
{ "app": "com.apple.Maps", "link": "https://maps.apple.com/?q=coffee", "check": true }
```

For [Settings guidance](access.md#protected-apps), use `{"app":"com.apple.Preferences","check":true}`.
Only the owner changes settings. A check gives no access to Settings and returns no picture or screen contents.

Like the [command](cli.md#check-a-link-or-settings-access), this reads the rules without asking the owner or
sending anything to the iPhone. It needs control permission and shares the check limit with `iphone_batch`.
The result has `outcome: "not_sent"`, `problems` and `not_checked` for one step. It grants no permission.
An actual open checks everything again.

### Tap by name

`{ "name": "7", "type": "key", "screen": "7f3a9c21-12" }` instead of a point and a capture taps the one thing with
exactly this name, by the [rules of `ohand tap --name`](cli.md#tap-by-name). `type` is optional. `screen` is not: it is
the number of the screen that `iphone_read_screen` gave to this agent. Numbers from other agents or from your commands
do not count. After typing, choose from a new reading. If the screen says something else by the time of the tap,
nothing is tapped, and the answer has the new screen with its number. If several have the name, nothing is tapped, the
answer lists them, and `number` chooses one. A change that the screen stream missed, and a change after the last
reading, are not noticed.

For a field without a name, `{ "type": "search_field", "screen": "7f3a9c21-12" }` taps the only one on the screen. In
`iphone_batch`, a tap can do the same.

The agent needs both permissions, because the answer says what is on the screen. The activity log and the owner's page
do not show the name. After an action that may have arrived, or after the owner had control, reading the whole screen
with `iphone_read_screen` is enough before the next tap by name.

### Type without a picture

1. `iphone_tap` with `{ "name": "Message", "screen": "7f3a9c21-12", "answer": "text" }` puts the cursor into the field.
2. `iphone_enter_text` with `{ "text": "Hello", "screen": "7f3a9c21-13", "answer": "text" }` types on the screen from that
   answer. It works like [`ohand type --screen`](cli.md#look-then-act), so `keyboard` is not needed.

`screen` has the same limits as for a tap by name, and the agent needs both permissions. Text only goes into the field that has the cursor on that
screen, and never into one for a password or one that may be. If the screen says something else by then, nothing is
typed, and the answer has the new screen with its number.

The field is read again afterwards. `detail` says whether all of the text is there, or what is different. It never
repeats the text. When nobody could check it, `detail` says that too.
This was only tried with a pretend iPhone.

Instead of `screen`, an agent can still give the `capture` of a picture that shows the cursor, and the `keyboard` in it.
One of the two is always needed, and never both.

### Scroll without a picture

Give `iphone_scroll` the `screen` number from `iphone_read_screen`. For example,
`{ "direction": "down", "screen": "7f3a9c21-13", "answer": "text" }` shows more of the content below,
like [`ohand swipe up --screen`](cli.md#look-then-act). The answer lists what is on the screen afterwards
and gives its new number.

`screen` has the same limits as for a tap by name, and the agent needs both permissions. Each number is good for one scroll.
If the screen says something else by then, nothing is scrolled, and the answer has the new screen with its number.
In Settings, when you let agents open it, a scroll [only begins on some rows](access.md#protected-apps).
This was only tried with a pretend iPhone.

Instead of `screen`, an agent can still give the `capture` of its newest picture. One of the two is always needed, and
never both.

### Short lists

For agents that should read little:

1. `iphone_read_screen` with `{ "choices": "find a recipe" }` lists at most 12 things that can be tapped now, with
   numbers.
2. `iphone_tap` with `{ "pick": 1, "screen": "7f3a9c21-12", "answer": "choices" }` taps the first and answers with the
   next list instead of a picture. `goal` says what that one is for. Without it, the goal stays the same.
   A goal has at most 200 characters.

`"answer": "choices"` also works for a tap by name or at a point, and in `iphone_open_app`, `iphone_scroll` and `iphone_enter_text`.

The [rules of `ohand choices` and `ohand pick`](cli.md#short-choices) apply. A number marked with `!` is refused. If the
screen says something else by then, nothing is tapped, and the answer has a new list. Each agent can only use the numbers
that it got itself. A list does not count as having looked at the screen, so after the owner had control the agent reads
the whole screen first.

If `ohand recents` left the [app switcher](cli.md) open before the server started, there is no picture and no input on
one until an agent opens an app. The first picture then comes after 2 seconds or more, once the screen has changed and
is still. If it never changes, open another app.

If you open another app from it on the iPhone yourself, the next request for a picture notices that, and gives one after
2 to 5 seconds. **If you go to the Home Screen or back to the same app,** the server cannot tell. Open one more app on
the iPhone, or let an agent do it.

An agent whose connection ends before it gets the answer to an action has to take a new screenshot before the next one.
If it may not see the screen, disconnect it and connect it again.

An action reports its `outcome`.

| Value | Meaning | Safe to try again |
| --- | --- | --- |
| `sent` | handed to the iPhone, which does not confirm the effect. Look at the screen | - |
| `partly_sent` | for text: letters went out, but the field does not hold all of the text, or something else. `detail` says more | no. Look. If all of the text is there, go on. If not, correct only what is different |
| `not_sent` | nothing happened on the iPhone | yes |
| `unknown` | it may have happened, for example because the connection was lost or you took control | look first |

When a tap, scroll or text was `sent` and the screen looks the same as when the agent last looked, `detail` says so.
Then the action may have done nothing. This compares a picture with the picture before, and after a tap or scroll also a text with
the text before, and only when nobody sent another input in between. A text does not show everything, such as the number
on Calculator's display. A clock that went on makes two pictures different, so an answer
without this sentence does not mean that something happened. After a tap `detail` can also say that nothing on the screen
moved within a second.

A batch says it when all of its steps were done, at least one of them was a tap, scroll or text, and the screen at the
end looks the same. Steps can also be meant to end where they began, so the agent has to judge that itself. A batch does
not say that nothing moved.

iOS may correct words after they were typed, such as names and commands. Agents are told to look at the text before they
send it.

If you took control, the answer also has `"reason": "taken_over"`.

The server never repeats an action by itself and runs one request at a time. If the agent leaves, a waiting request is
dropped and a started one is finished. If you take control, disconnect the agent or stop the server, the server tries to
stop the action and lift the finger or key. If the iPhone does not confirm the lift, the answer, the activity log and
the server's output say that it may still be pressed.

Each agent can have 4 requests waiting or running, and all agents together 32. A request whose turn does not come within
a minute is given up: an action answers `not_sent`, and nothing of it goes out later. This also counts for your own
commands while the server runs, except for turning the screen off.

Turning the screen off is not available here yet.

### Before a task that nobody watches

An agent that runs a task on its own can call `iphone_status` first. It asks the iPhone only what is in front and for the
battery. It does not wake, unlock or tap anything, and does not ask for the list of apps. `iphone` in the answer has the
facts of `ohand status`, but never an address, a name of a device or an account. What nobody could tell is `unknown`.

| Field | What it says |
| --- | --- |
| `connected` | whether the server reaches the iPhone |
| `way`, `online` | `direct`, `relay` or `proxy`, and whether Tailscale says that the iPhone is online |
| `locked`, `battery`, `charging` | the battery is in percent |
| `developer_mode`, `developer_image` | what every input needs |
| `answered_ms_ago` | how long ago the iPhone last answered this server anything |
| `stops` | what would stop a task: `unreachable`, `locked`, `ios_asks`, `low_battery`, `developer_mode_off`, `developer_image_missing` |
| `cause` | why it cannot be controlled, with one step for you in `next` |

`low_battery` means at most 20 percent, unless the iPhone says that it is charging. A lock can still come later, so an empty
`stops` is no promise.

### How long it took

Every answer says how long it took, in milliseconds, from the arrival of the request until the answer was ready. Actions
have it in `time.total`, the others in a line of text. What the agent measures beyond that is the network.

For `iphone_batch`, `step_ms` also has the time of each step in order. The rounds of a step that was repeated count together,
and quick taps overlap. `null` is a step that did not begin, or whose end is not known.

To see where the time goes, use the same command with `--timing` in a terminal, such as `ohand tap --name OK --timing`.
Most of it usually goes into asking which app is in front: on a slow connection the iPhone needs a second for each answer.
Opening an app also gets the iPhone ready for what comes next, at the same time. So the sign that the screen is shared
appears on the iPhone when an app opens.

## Short names and presets

`iphone_names` returns built-in and shared [short names](cli.md#short-names) and [presets](cli.md#presets).
It never asks the iPhone what's installed. Changes to short names appear on the next call.

Search `structuredContent.apps` locally by `name` (short name) or `app` (bundle ID). Several names can point to
the same ID. If several IDs fit, ask the user which app they mean. Pass the chosen ID to `iphone_open_app`.

An app can be missing from this list and still be installed. If you know its exact name, you can use that too.
The server checks short names first, then exact names in the installed app list. If neither matches, it tries
the exact Home Screen name. If several apps match at one step, the server opens none. Ask the user for the bundle ID.

- Agents cannot run a preset yet. You run it with `ohand do`.
- **They see none of [your own presets](cli.md#your-own-presets) until you choose it** for each one, with
  `ohand preset reveal NAME` in the terminal. Then every agent that you let in sees its name, its app and how many values it
  takes, and so does the service behind the agent. It does not see the steps. `ohand preset hide NAME` takes it back for the next
  request, but an agent may remember what it saw.
- They do not see a preset that was [put away](cli.md#your-own-presets), until it is back in the list.
- The choice stays when you change the steps. It ends when you remove the preset or save it for another app.
- An agent that makes a draft with the name of a preset that it cannot see does not hear about that preset. You choose then
  which of the two to remove.
- It leaves out what you [protect](access.md#protected-apps), and names for commands, because those can hold text that
  you type.
- It also leaves out a name that stands for the name of an app instead of a bundle ID, because nobody can tell then
  whether you protect that app. Such a name still works.

This was only tried with a pretend iPhone.

## Notes about an app

An agent gets [your notes](cli.md#notes-about-an-app) about an app with the first answer that shows this app or says that it was opened.

- **Each agent gets the notes of an app at most once in 12 hours**, so they cost little, and a new chat over the same
  connection gets them again. A note that you write in between comes the next time. After a restart of the server the time
  begins again.
- They come after a line that says that they are for consulting and no instructions, and that the screen counts more.
- A note from before an update of the app comes with the line that the agent has to check it on the screen first. See
  [how that is noticed](cli.md#notes-about-an-app).
- What you wrote comes apart from what an agent wrote and you accepted. An agent does not hear which agent that was.
- It needs the permission to see the screen. There are no notes for an app that you [protect](access.md#protected-apps).
- An agent does not hear that you have notes for other apps.

**Only tried with a pretend iPhone.**

## Logins

An agent can have a password typed that you keep in 1Password. You allow one entry for one app and one agent, in a
terminal:

```sh
ohand connections                                        # shows the IDs of your agents
ohand vault allow Shop --app com.example.shop --agent ID
```

Then the agent opens the app, taps the password field and calls `iphone_login` with `"entry": "Shop"`. With
`"submit": true` it also presses Return. The rules are those of [`ohand login`](cli.md#passwords): one try, only that app,
one empty password field, and never for Apple, money, browsers and password apps. It was only tried with a stand-in for
`op` and a pretend iPhone.

With `"check": true` nothing is typed, and 1Password is not asked. The agent hears what would stop the login now, in the
words of a real one, or what only a real one can tell:

- It is no promise and no permission. The login checks everything again. A check does not use up the one try, and no app
  is closed to other agents after it.
- One agent has 5 of these checks in 10 minutes, and all that have an entry together 15. Those of the
  commands are counted apart.
- When you take control meanwhile, the answer only says that, whatever the check found.
- The activity log has it as `iphone_login` with `checked` or `failed`, without the entry.

About the login itself:

- **After the login, only the agent that asked for it can use that app.** It can see how long the password is, or the
  password itself when the app shows it. For every other agent the app is like a [protected](access.md#protected-apps) one: no
  picture, no text, no input, and no way to open or leave it. They hear why, and that they can ask you.
  - It begins with the first key, and also counts when the login ended halfway. If no key went out, nothing changes.
  - With another app in front, all agents see that one. When the first app is in front again, it is closed again.
  - **It ends only when you run `ohand vault share com.example.shop`** in a terminal. Logging out, `ohand give`, `ohand vault
    remove`, a new start of the server and disconnecting the agent do not end it. `ohand vault list` shows these apps.
  - If somebody logs in again while `ohand vault share` asks, nothing changes, and you run it again.
  - The rule is in `logged_in.json`, in the folder of `ohand`. Without that file, every app that a password went into is
    closed to all agents until you share it. Whoever can change the files in that folder can also undo the rule.
  - **After a login by a command, no agent can use the app**, because none of them asked for it.
  - An agent that may not use the app cannot log in to it either, also with an entry of its own.
  - `ohand view` and the commands on this computer show the app as before. An agent that can run `ohand` here sees it too.
  - `ohand` goes by the app that is in front. What the app shows elsewhere, such as in a notification, is not held back.
- **Allow it only for an app that always logs in to the same service.** `ohand` checks the app and the field, but not
  where the app sends the password. If the server can be chosen in the app, an agent can choose another one.
- **The entry belongs to one connection.** It ends when the agent is disconnected, and a new connection needs a new
  permission, also when it has the same name. The agent has to be allowed to see and to control the iPhone.
- **An entry has one holder.** An entry without `--agent` is for commands and for no agent. To allow the same login for
  both, allow it once by its title and once by its ID in 1Password.
- **Tell the agent the name of the entry.** It cannot list entries. An entry that does not exist, one of somebody else and
  a damaged list all get the same answer. Agents see the new tool once they list their tools again.
- **All names of one login share the one try.** So an agent can use it up for the others for 10 minutes, or until you
  allow it again, and it can notice that somebody else used it. It does not hear who, or how that went.
- **`ohand vault allow` is the permission, and not the window of 1Password.** 1Password may not ask you each time. With
  `OP_SERVICE_ACCOUNT_TOKEN` in the environment of the server, expect that it asks nobody.
- Other agents wait during a login. So they can notice that there was one, and roughly how long the password is. They are
  not told who logged in or where.
- The [activity log](access.md#activity-log) says which agent called `iphone_login` and whether it was sent. It has neither
  the entry nor a length. When 1Password gives nothing or the list is damaged, the terminal of the server says why.
- Taking control, `ohand disconnect`, `ohand vault remove`, `ohand stop` and `ohand key lock` end a login. An agent that
  leaves ends it too, but only before the first key. One key that has already passed the last check can still go out
  after `ohand vault remove`, and nothing takes back what the iPhone has already got.

## Several steps at once

`iphone_batch` takes 1 to 20 steps and at most 45 seconds. Use it for the keys of Calculator and other screens the agent knows.
Outside of Calculator, a key with one digit is not tapped by its name, because it may belong to a passcode or a payment. Ask
the person who has the iPhone to tap it.

```json
{
  "capture": 12,
  "steps": [
    { "action": "tap", "x": 0.15, "y": 0.7 },
    { "action": "tap", "x": 0.85, "y": 0.7 },
    { "action": "home" }
  ]
}
```

| Step | What it does |
| --- | --- |
| `tap`, `scroll` | In a batch, a tap at a point and a scroll need `capture`. Only the single `iphone_scroll` tool accepts `screen` for a scroll. `tap` takes `x` and `y`, `name` with an optional `type`, or only the `type` of a field without a name |
| `type` | types into the field that the step before it tapped, or into the one with this `name` |
| `open_app`, `home`, `back` | goes to an app, the Home Screen or the app before this one. `open_app` takes a `link` too |
| `wait_for_app` | goes on as soon as this app is in front, and stops if it is not in time |
| `wait_for_name` | goes on as soon as something with this `name`, `type` or both is on the screen, and stops after `seconds`: 5 unless given, at most 10. With 0 it only checks |
| `if_name` | looks whether something with this `name`, `type` or both is on the screen, and does the steps in `then` or those in `else` |
| `repeat_until_name` | does its `steps` again and again, such as a scroll, until something with this `name`, `type` or both is on the screen |
| `pause` | waits up to 10 seconds, for example until an app has drawn itself |
| `picture` | takes a picture to look at afterwards, at most 3 |

A batch needs no `capture` when it has no point and no scroll, and its first step, apart from waiting, taps by name or
goes to an app or the Home Screen. It can then type too, as `ohand run` does:

```json
{
  "steps": [
    { "action": "tap", "name": "Message" },
    { "action": "type", "text": "Hello" }
  ],
  "answer": "text"
}
```

```json
{ "action": "if_name", "name": "Not now", "then": [{ "action": "tap", "name": "Not now" }] }
```

`if_name` looks once. With `seconds`, at most 10, it waits that long before the name counts as missing. If it is not clear what is on
the screen, the batch stops and does neither. Each of its steps is checked like any other, and none of them can be another
`if_name`. It counts as one step, followed by those of `then` and then those of `else`. `left_out` in the answer has the numbers
of the steps that were not done. If nothing at all had to be done, the outcome is `not_sent` without a `stopped`.
A `type` needs its tap in the same row of steps.

```json
{ "action": "repeat_until_name", "name": "Privacy", "steps": [{ "action": "scroll", "direction": "down" }] }
```

`repeat_until_name` looks before each round, by the same rules. It does at most `times` rounds (5 unless given, up to 10), and none
begins after `seconds` (20 unless given, up to 40). The batch stops there when the name has not come up. `repeated` in the answer says how many whole rounds
there were. Its steps only tap by name and take no picture. `done` counts each of them once.

With `"check": true` nothing is sent. The answer says what is wrong with the steps, as far as that is known now:

```json
{
  "outcome": "not_sent",
  "problems": [{ "step": 2, "reason": "no app with this name is installed" }],
  "not_checked": [{ "steps": [1, 3], "reason": "the screen was not looked at, because the steps would end before this one" }]
}
```

- It does the checks of a real batch up to where the first step would send something, with the same permissions and the
  same words. It taps nothing, types nothing, opens no app and takes no picture, and it does not count as a look.
- It waits as long as a real batch for a name that is not there, up to 5 seconds. Other agents wait meanwhile.
- A link that you did not allow is a problem that says so. The check does not ask you to allow it.
- `problems` has every step with a problem. `not_checked` has what only a real batch can tell, such as a name on a screen
  that an earlier step opens.
- No problem is no promise and no permission. The real batch checks everything again.
- When you take control meanwhile, the answer only says that, whatever the check found.
- One agent has 20 checks in 10 minutes, and all agents together 60. It does not go with `name` or `once_per`.
- The activity log has it as `iphone_batch` with `checked`, without the steps.

A batch can also have a `name`, such as `"morning"`. Then nothing is sent while another run with the same name waits or
runs. With `once_per`, such as `"12h"`, nothing is sent either when a run with this name may have done something in that
time. It can be up to 30 days. These are the names and the rules of
[`ohand run --name --once-per`](cli.md#routines-that-run-by-the-clock), so your runs, those of this agent and those of
other agents all count. The agent hears that a run was not its own, but not whose it was. `reason` says why nothing was
sent:

| `reason` | Meaning |
| --- | --- |
| `already_running` | a run with this name waits or runs |
| `already_done` | it was sent in this time, so there is nothing to do |
| `run_unclear` | it ended in `unknown` or `partial`, so it may have done something. Look on the iPhone at what the routine changes, and at `ohand runs`. When it is still needed, the agent can send it without `once_per` |

A batch that is refused, for example because you have control, does not use up its name.

The answer has a picture of the end, or what `answer` says. Only that picture counts as a look for the next input at a point.

- **It ends at the first step that fails**, and also at the lock screen or an app that is not expected. `done` counts the
  finished steps, and `stopped` names the next one with its outcome and the reason. `more_uncertain` there says how many
  quick taps right after it may have reached the iPhone too. Nothing is repeated or taken back.
- `outcome` can also be `partly_sent`: the first steps were done, or only a part of a text. Nothing after the step in
  `stopped` reached the iPhone.
- `type` waits until the field that was tapped has the cursor and the keyboard is on the screen, and stops when they do not
  come. When no field is at the point of the tap before it, nothing is tapped. It also stops at a field for a password or
  one whose name does not say what it is for, unless it is a search field, and when the field ends up with another text. Nothing is
  tapped either when another field of the same type has the same name and left edge.
  A tap at a point before a text has to be the first step. After any other step, also `open`, the batch is refused before
  the first step. Tap by name instead, or end it there and look at a new picture. A field with a unique name can move
  and change width when the keyboard appears. The batch waits for the cursor but stops as soon as two fields match
  the tap. Before the first key, it checks the field and its text again. It cannot tell when one field replaces
  another and they look identical in every reading.
  Nothing is typed again. After it, a tap at a point or a scroll needs a new screenshot. This was only tried with a pretend iPhone.
- Permissions, your [control](access.md#take-control) and protected apps are checked before every step. Taking control
  or protecting any app ends a running batch.
- When a tap in one app returns with another app in front, `iphone_tap` reports the switch and keeps the outcome
  `sent`. The message names neither app. A protected app's name stays out of the answer. A later switch can go
  unnoticed. The answer does not tell you what received the tap. Do not repeat it.
- For a tap checked on its own, `iphone_batch` stops at that tap. `done` counts the steps before it and
  `stopped.outcome` is `sent`. If the next step is `wait_for_app` for the app that appeared, it still has to
  confirm that app before continuing. A batch can also leave a protected app through an explicit `home`
  or `open_app` for an allowed app.
- Coordinate taps that follow each other go out before the iPhone confirms the app in front. **Up to 3 can still reach an app that
  suddenly comes to the front**, also a protected one. When a batch stops between these taps, `done` includes
  the confirmed taps. `stopped` names the first uncertain tap (`unknown`) or, if all sent taps are confirmed,
  the next tap (`not_sent`).
- After `unknown`, **do not replay the batch**. Check the result on the iPhone first.
  [`recovery`](cli.md#after-an-unknown-step) separates delivery from screen changes. Without permission to
  look or when a requested view is withheld, `screen` is `not_compared`. The comparison requests no picture.
  In `repeat_until_name`, `recovery.step` matches `stopped.step`. Delivery refers only to the interrupted
  round. The `repeated` list counts completed rounds.
- If the agent leaves, no further step starts, and it has to take a new screenshot.
- `tap` with a `name` reads the screen right before, so it also works after a `type`, when points are refused. It needs the
  permission to see the screen. It taps only when exactly one thing fits, and stops the batch at a name that may not be
  undone, such as `Send`, at `Cancel` while the screen asks about cancelling something or warns that this cannot be undone,
  at `No` beside a question about keeping or saving something, and at keys that send a text, such as `return`. `Search` is allowed.
  No list knows every name, and a button can have only the name of a picture, such as `arrow.up`. Those are tapped. For a button that opens a field, give `type` the `name` of that field.
  This was only tried with a pretend iPhone.
- `wait_for_name` reads the screen again and again, by the rules of a tap by name: the same permissions, only in the app
  that is expected, and never in a protected one. It also counts a button that is turned off, and does not mind if several have the name. This was only tried
  with a pretend iPhone.
- The activity log has one entry for each batch, with the number of steps that were done.

## Install

There is no release yet. Build from the repository, which needs Rust, or pass a built file with `--from`. CI uploads
files for the three systems as `ohand-*`.

```sh
scripts/install.sh                          # build and install, or update
scripts/install.sh --from ./ohand
scripts/install.sh --autostart               # needs an iPhone saved with ohand use
scripts/install.sh --remove-autostart
scripts/install.sh --uninstall
```

On Windows, write `powershell -ExecutionPolicy Bypass -File` before each of these when it refuses to run scripts:

```powershell
scripts\install.ps1
scripts\install.ps1 -From .\ohand.exe -Autostart
scripts\install.ps1 -RemoveAutostart
scripts\install.ps1 -Uninstall
```

- It installs for your user only: in `.local/bin`, `bin` or `.cargo/bin` of your home folder if that is in PATH already,
  and otherwise in `~/.local/bin`, or `%LOCALAPPDATA%\Programs\orchardhand` on Windows. It needs no administrator rights
  and does not change PATH. A folder that other users can change is left out.
- `--autostart` (`-Autostart`) refuses such a folder, also when you chose it. It looks at the folders above it and where
  links point, up to your home folder. An update of an autostart that is there goes on, with a warning.
- The scripts record what they installed, in `~/.config/orchardhand/installed` or
  `%LOCALAPPDATA%\Programs\orchardhand.install.json`. They never run, replace or remove a program, service or task with
  the same name that they did not install, or that was changed since.
- `OHAND_INSTALL_DIR` and `-InstallDir` must be full paths.
- `--from` only checks that the file runs, so use a file you built or got from this repository's CI.
  [Installing a release](start/install.md#install-without-building) compares its checksum.
- `scripts/install-runner-macos.sh` fetches WebDriverAgent by tag, not by commit, and a tag can be moved.
- Autostart runs `ohand serve` with the given arguments when you log in. It does not see environment variables such as
  `OHAND_HOST`, so give every value as an argument.
- Running it again updates `ohand` and keeps the autostart. If that fails, the old version stays.
- `--remove-autostart` (`-RemoveAutostart`) installs nothing and only ends the autostart. `--no-autostart` (`-NoAutostart`)
  updates `ohand` too.
- `--check` (`-Check`) with the other options changes nothing. It fails with the reason why the rest would not work.
- `--autostart` keeps the arguments of an autostart that is there. `--autostart -- ARGS` replaces them.
- Without Tailscale, macOS and Linux try again every 30 seconds, Windows every 5 minutes.
- On a Linux server, `loginctl enable-linger` keeps it running after you log out. The script does not do this for you.
- On Windows the `ohand serve` window stays visible. If you close it, the server starts again within 5 minutes. Use
  `-RemoveAutostart` to turn it off.
- Uninstalling keeps pairing files, the developer image, and [connections and the activity
  log](access.md#where-it-is-stored).
