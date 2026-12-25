# First start

From nothing to an AI agent that uses your iPhone. This page has only the steps. It has no pictures and no tables, so you
can also listen to it.

Before you begin, you need:

- An iPhone with iOS 27 or later, and a computer with macOS, Windows or Linux.
- [Tailscale](https://tailscale.com) on both, with the same account.
- The same Wi-Fi for both, once.
- An AI agent that can run commands. Let it run on another computer, or as another user of this one.
  [Why](../safety.md)

## 1. Install `ohand`

There are no downloads yet, so this builds it. [What the build needs](install.md#what-you-need)

```sh
git clone https://github.com/oobg/orchardhand
cd orchardhand
scripts/install.sh               # Windows: scripts\install.ps1
```

## 2. Do what the setup says

It begins by itself after the installation, in English or Korean. You can also start it yourself, at any time:

```sh
ohand setup
```

It says one thing at a time, and notices when you have done it. Press Return to hear it again. For a new iPhone, it asks for
these:

1. On the iPhone, open Settings > Privacy & Security > Developer Mode, and turn it on if it is off. The iPhone restarts.
2. On the same page, choose **Pair with orchardhand**, and confirm.
3. If the iPhone asks for its passcode, type it on the iPhone. `ohand` never asks for it.
4. Type the six digits from the computer on the iPhone.

If you stop halfway, run `ohand setup` again. It goes on from there.

## 3. Invite your agent

The setup goes on with this. Unlock the iPhone and press Return on the computer. A page opens on the iPhone.

1. On that page, choose **Invite an agent**, then **Copy**.
2. Paste the text to your agent. Until it is used, the text is a secret. It works once, for 10 minutes.

Is your agent on this computer, or did the page not open? Type `c` and press Return, and the text is copied here.

## 4. Let it try

Ask your agent to open the Calculator and press 7. When it has done that, the setup says that you are all set.

It then asks whether `ohand` should start by itself when you log in to the computer. Type `y` for yes. Otherwise your agent
can use the iPhone as long as the window is open.

## From then on

- **Take the iPhone back at any time:** `ohand take`. Your agent can go on after `ohand give`.
- **After the iPhone restarts:** unlock it once.
- **After the computer restarts:** log in. If `ohand` does not start by itself, run `ohand setup` again. Your agent needs no
  new invitation, unless it was away for 30 days.
- **For another agent:** `ohand invite`.
- **When something does not work:** `ohand status` says why, and what to do.

Read [Safety](../safety.md) before you let an agent do more.

**How it was tested:** the setup only with a pretend iPhone so far, and not with a screen reader.

More: [everything the setup does](../reference/setup.md), [every way to invite an agent](../access.md#invite-an-agent),
[a cloud agent](../guides/cloud-agent.md), [connecting by hand](connect.md).
