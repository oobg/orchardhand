# First start

From nothing to an AI agent that uses your iPhone. This page has only the steps. It has no pictures and no tables, so you
can also listen to it.

Before you begin, you need:

- An iPhone with iOS 27 or later, but not of the iPhone 18 family yet, and a computer with macOS, Windows or Linux.
- [Tailscale](https://tailscale.com) on both, with the same account.
- The same Wi-Fi for both, once.
- Only for step 3 and later, an AI agent that can run commands. Let it run on another computer, or as another user of this one.
  [Why](../safety.md)
- If the agent runs on another computer, that computer in the same Tailscale network. For one in the cloud, follow way 1 of [Use a
  cloud agent](../guides/cloud-agent.md) first.

You can [check the iPhone from this computer](../reference/status.md#before-inviting-an-agent) before signing in to
an AI service or sharing anything with an agent. Connecting can [download developer files and ask Apple for a
signature](../reference/status.md#what-the-computer-requests) before you agree to a tap.

## 1. Install `ohand`

There are no downloads yet, so this builds it. [What the build needs](install.md#what-you-need)

```sh
git clone https://github.com/oobg/orchardhand
cd orchardhand
scripts/install.sh
```

On Windows, the last line is this one. It lets only this script run, and changes no setting:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

## 2. Do what the setup says

It begins by itself after the installation, in English or Korean. You can also start it yourself, at any time:

```sh
ohand setup
```

The first time, it asks whether you listen to the screen, for example with a screen reader. If not, only press Return.
It says one thing at a time, and notices when you have done it. Press Return to hear it again. For a new iPhone, it asks for
these:

1. On the iPhone, open Settings > Privacy & Security > Developer Mode, and turn it on if it is off. The iPhone restarts.
2. On the same page, choose **Pair with orchardhand**, and confirm.
3. If the iPhone asks for its passcode, type it on the iPhone. `ohand` never asks for it.
4. Type the six digits from the computer on the iPhone.

If you stop halfway, run `ohand setup` again. It goes on from there.

**Optional, before you invite anyone.** To [check screen reading or one tap](../reference/status.md#before-inviting-an-agent),
press Control-C when setup offers to invite your agent. The invitation pauses these checks, even in another terminal.
After the check, run `ohand setup` again. It uses the saved pairing.

## 3. Invite your agent

Keep the iPhone unlocked. The first invitation asks your agent to open Calculator and read the display.
It asks for one tap on 7 only at zero with no calculation in progress. If you left 7 on the display, the agent
should tell you that and leave it alone.

**If you talk to your agent on this computer:** type `c` and press Return. The invitation is copied here. Paste it to your
agent.

**If you talk to it on the iPhone or elsewhere:** unlock the iPhone and press Return on the computer. A page opens on the
iPhone.

1. On that page, choose **Invite an agent**, then **Copy**.
2. Paste the text to your agent.

Until it is used, the text is a secret. It works once, for 10 minutes. If the page does not open, type `c`.

## 4. See that it works

Ask your agent what Calculator showed before and after. Opening the app or finding a 7 already there
does not confirm a tap. If the result is uncertain, leave the calculation alone.

If your agent left 7 alone, setup can wait up to 90 seconds after the app opens.
When you hear that setup is waiting for input, type `k` and press Return to skip just the wait.
Input stays unconfirmed. Your agent can still use the iPhone.

The setup then asks whether `ohand` should start by itself when you log in to the computer. Type `y` for yes. Otherwise
your agent can use the iPhone as long as the window is open.

## From then on

- **Take the iPhone back at any time:** `ohand take`. Your agent can go on after `ohand give`.
- **After the iPhone restarts:** unlock it once.
- **After the computer restarts:** log in. If `ohand` does not start by itself, run `ohand setup` again. Your agent needs no
  new invitation, unless it was away for 30 days.
- **For another agent:** `ohand invite`.
- **When something does not work:** `ohand status` says why, and what to do.

Read [Safety](../safety.md) before you let an agent do more.

**How it was tested:** [an earlier setup on a Mac](https://github.com/oobg/orchardhand/issues/111#issuecomment-8061930016)
reached the first tap on a real iPhone. The new instructions were checked with a pretend iPhone only.
We have not tried them with a screen reader.

More: [everything the setup does](../reference/setup.md), [every way to invite an agent](../access.md#invite-an-agent),
[a cloud agent](../guides/cloud-agent.md), [connecting by hand](connect.md).
