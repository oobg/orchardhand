# `ohand setup`

Connects your iPhone, one step at a time. Run it again at any time: it looks at how things are and does only what is
missing.

```sh
ohand setup
```

This page has every detail. [First start](../start/first-start.md) has only what you do. After the first [installation](../start/install.md#install) in a terminal it begins by itself.

The first time in a terminal, it asks one thing: whether you listen to the screen, for example with a screen reader. The
answer is no unless you type `y`. Setup asks that only once, and `ohand listening on` or `off`
[changes it later](../cli.md#output-for-screen-readers).

It goes through these steps:

1. Tailscale is on, on this computer.
2. Your iPhone is in Tailscale and online.
3. The iPhone is paired. If not, you choose **Pair with orchardhand** on the iPhone, type its passcode there, and then the
   6 digits from the computer. Both have to be on the same Wi-Fi for this.
4. The iPhone that was paired is found in Tailscale and saved, as with `ohand use`. If several of your iPhones or iPads
   are online, setup shows their names and asks which one it is. From then on it connects only to one that you chose, also
   when only one is left. If only one is online from the start, it does not ask. The one you choose has to prove that it
   is the paired one. Without a terminal, setup ends there and says the names. `ohand setup --iphone NAME` names the one
   in advance. If several online iPhones match, choose by number in a terminal. For a shared or missing name, compare
   the last part of the address in Tailscale. Once asked, you must choose even if your saved iPhone comes back.
   If proof fails and another iPhone appears under that name, setup asks before trying it.
   If you chose the wrong number, setup asks again. After a restart, it waits for the iPhone you chose
   and saved. Without a terminal, an ambiguous choice stops setup.
   Setup checks the selection against a fresh list before asking for proof. If it cannot confirm the choice, run setup
   again. The list alone cannot prove identity. If another iPhone is saved already, setup says so and stops.
   The same pairing check finds a saved iPhone that came back with a new address.
   After the first pairing on this computer, agents may [open Settings for you](../access.md#protected-apps) from then on. Setup
   says so, and how to keep them out. Settings stays as it was without a terminal, when there already was a pairing, when you
   changed the rules, or when it was decided before with `ohand protected` or by setup. Deleting the pairings does not
   change that.
5. Developer Mode is on and Apple's developer image is there.
6. It asks for a picture once and discards it. You can [check screen reading and one tap](status.md#before-inviting-an-agent)
   separately before inviting anyone.
7. In a terminal, it starts the server for agents in this window, and [invites your agent](../access.md#invite-an-agent).
   It first says that the computer of your agent has to reach this one over Tailscale. For an agent in the cloud, see
   [Use a cloud agent](../guides/cloud-agent.md).
   You make the invitation yourself, on the iPhone or by typing `c`. Setup never makes one unasked.
   After `c`, Return repeats the instructions without showing the invitation again.
   If setup cannot tell whether the invitation was used, check with your agent first.
   Another invitation in the same setup session will then leave out the tap request.
   The first message asks the agent to open Calculator. It asks for one tap on 7 only when the display is zero,
   All Clear is available and no calculation is in progress.
   It asks the agent to leave an existing 7 alone and never clear or retry. This is an instruction to the agent.
   It does not limit the agent's permissions. An invitation from `ohand invite` includes no such task.
8. Setup reports when the agent sends a tap, scroll or text. Ask the agent what changed.
   Opening an app or finishing a batch alone cannot confirm input. The log does not list the steps in a batch.
   After 90 seconds with only that evidence, setup says it could not confirm a tap.
   Once the invited agent connects, setup offers a shortcut while waiting for input. Type `k` and press Return
   to stop waiting with input unconfirmed. This leaves the agent's permissions and any work in progress alone.
   If a finger or key may still be down, setup keeps waiting. You can type `k` again after the input ends.
   Setup offers no shortcut when `--at-login` would restart the server without asking.
   Then it asks whether the server should start by itself when you log in.
   The answer is no unless you type `y`. Without that, the server runs as long as the window is open.

When you have to do something, it says one thing, and where it is on the iPhone. You do not have to come back to the
computer: it notices when that is done, and goes on. Press Return to hear the present thing again, for example the digits.
Press Control-C to stop.

On Windows and macOS, if the Tailscale command is missing, hangs or returns empty or broken JSON, setup can try the
installed app within the same time limit. It keeps the first valid answer, even when Tailscale is off or signed out.
If a reply repeats a device identifier, setup stops before connecting, even with a saved iPhone.

While it waits, it reads the state of Tailscale on this computer every 2 seconds. That sends nothing to the iPhone. It
asks the iPhone itself, for example if it is still locked, after 5 seconds and then less and less often, up to every 40
seconds.

For the pairing it waits until you stop it. **Type the passcode of the iPhone only on the iPhone.** `ohand` never asks for
it. There are 5 minutes for the passcode, and then 5 minutes for the digits. After wrong or old digits, choose **Pair with
orchardhand** on the iPhone again and new ones appear. If no iPhone comes, setup says what can be the reason. **If a menu or the button is not there, press
Return** to hear at once what helps. After 3 minutes, or when it has told you about the cable, it also looks for an iPhone on the cable and asks it to show Developer Mode, as `ohand pair --show-developer-mode` does.

- After three wrong tries it waits 30 seconds, then 1 minute, 2, 4 and 8. After that it goes on only when you press Return.
- If a pairing stops again and again before anybody types digits, it no longer says every new number. Press Return to hear
  the present one.
- **If it says "Paired" and you typed no digits**, press Control-C and run `ohand setup --pair-again`. Somebody else on the
  Wi-Fi may have typed them. They cannot control your iPhone with that.

Without a terminal it does not wait. It ends with exit code 1, and you run it again afterwards. Only for the pairing it
waits up to 5 minutes.

It speaks English or Korean, like the computer. To choose, set `LC_ALL`, for example `LC_ALL=en_US.UTF-8 ohand setup`.
Reasons that come from other parts of `ohand` are in English in both, after what you can do. In Korean, the menus of the
iPhone get their English names too when you press Return to hear them again.

If a server for this iPhone runs already, setup uses that one and does not ask about the login. `--at-login` changes
nothing then, and setup says so. If an agent was let in before, it invites no other one. Use `ohand invite` for that.
Control-C then ends only the setup: an agent that is connected stays connected, and setup says how to disconnect it.

Agents that were let in before `ohand` noted for which iPhone may use this one only if you say so. Setup asks once, and the
answer is no unless you type `y`. For an iPhone that was paired just now, or without a terminal, it does not ask and
disconnects them.

While the server runs in this window, setup also says what you have to know about it, in your language. For example, an
invitation that came a second time, or a finger that may still be down on the iPhone.

Without a terminal it starts no server and invites nobody. `ohand setup --at-login` starts the server now and at every
login without asking, also without a terminal. `ohand setup --not-at-login` ends that. It installs nothing and leaves
`ohand` as it is.

## What it keeps

The pairing is a file named `pairing-1.plist` in the folder of `ohand`, readable only by you. **Anyone with this file can
control the iPhone.** It is never shown and never written over. If setup ends after the pairing and before the
iPhone was found, the next run uses that file, so you type the code only once.

If the iPhone proves to be the paired one and then refuses the pairing, setup says so and makes a new one by itself, once.
It never does that because another device answered, or for an iPhone that is saved with a proxy.

If the iPhone of the newest pairing is not in Tailscale, the next run goes on with the saved iPhone from before, once that
one has proved itself. It keeps the newest pairing and looks for its iPhone first every time.

`ohand setup --pair-again` makes a new pairing in a new file, for example after the iPhone was erased. The old file stays.
If the file with the saved iPhone is damaged, this repairs it. `ohand` then cannot tell if you had set up a proxy, says so,
and connects without one. If that ends before the iPhone was found, the next run asks first. Without a terminal it stops
there.

It needs no administrator rights and changes no settings. Only after your `y`, or with `--at-login`, the server starts with
your login. For that, setup installs `ohand` as [the install script](../serve.md#install) does. It first
looks whether that will work. If not, for example because `cargo install` put `ohand` there, the server in the window goes
on and setup says why.

## What it cannot do

- If Developer Mode is missing in Settings, the cable is needed once.
- It does not take `--host`, `--pairing-file`, `--runner` or `--proxy`, or their environment variables. Use [`ohand pair` and `ohand
  use`](../start/connect.md) for those. An iPhone that is saved with a proxy is only checked.
- While `ohand serve` runs, it checks nothing and pairs nothing. For a new pairing it waits until you stop the server.
- It pairs over Wi-Fi only. For the cable, use `ohand pair --cable`.

**How it was tested:** [an earlier run on macOS](https://github.com/oobg/orchardhand/issues/111#issuecomment-8061930016) reached the first tap
on a real iPhone. The new invitation and setup messages were checked with a pretend iPhone and terminal.
They have not been tried with a real agent or a screen reader.
The menus up to the passcode were checked in Korean on iOS 27.2.1. The English list and button names are unconfirmed.
