[한국어](README.ko.md)

<p align="center">
  <img src="assets/logo.png" alt="orchardhand logo" width="180">
</p>

<h1 align="center">orchardhand</h1>

<p align="center">Give your AI agent a real iPhone. Let it see, tap, and type.</p>

`ohand` controls an iPhone with iOS 27 from a computer, over Tailscale. The iPhone needs the Tailscale app but no
special one for `ohand`, and you need neither a Mac nor a paid Apple developer account. The iPhone 18 family is not
supported yet.

```sh
ohand open com.apple.calculator
ohand screen --image now.png
ohand tap 0.5 0.25               # fractions of the screen, from the top left
```

- **Are you an agent with your own cloud computer, or do you use one?** Follow [Use a cloud
  agent](docs/guides/cloud-agent.md).
- **You use VoiceOver?** `ohand setup` is made to be heard, but was not checked with a screen reader yet. [Set up without
  looking at the screen](docs/start/without-looking.md) has every step by hand.

> **Early experiment.** It was tried on two iPhones (iOS 27.2.1) from a Mac. Windows and Linux builds pass their tests,
> but no iPhone was controlled from them.

## What works today

| | Tried on |
| --- | --- |
| Take a screenshot, tap, open an app, lock the screen | a real iPhone |
| Type Korean and English with keys, like a keyboard | a real iPhone |
| Put Apple's developer image back after a restart | a real iPhone, once |
| Say [why the iPhone cannot be controlled](docs/reference/status.md) and what to do | the check on a real iPhone, the causes on a pretend one |
| [Wait for the owner or run a program](docs/reference/events.md#wait-and-hooks) when control changes hands, run a routine [only once in a while](docs/cli.md#routines-that-run-by-the-clock), list [what a Safari tab sends](docs/network.md), take control [with a shortcut on the iPhone](docs/access.md#from-the-iphone) | a pretend iPhone only |
| [Rust module](docs/guides/open-connection.md) that keeps one connection open, checks the app in front and types Korean and English with keys | a real iPhone, in part |
| [MCP server](docs/access.md) for AI agents. You invite or approve each agent and can take control back at any time | a pretend iPhone. One agent used the Calculator of a real one, once and without HTTPS |
| [Read the screen as text](docs/cli.md#read-the-screen), or through a [runner app](docs/guides/runner.md) that you sign | a pretend iPhone and runner only |

Some taps are lost, so look at the screen after each one. The first `ohand` command opens a connection, which iOS
refuses on cellular data, and the next ones use it again.

## Install

There are no downloads yet. This builds `ohand` with [Rust](https://rustup.rs) 1.89 or later and installs it for your user:

```sh
git clone https://github.com/oobg/orchardhand
cd orchardhand
scripts/install.sh
```

On Windows, the last line is this one. It lets only this script run, and changes no setting:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

Building also needs Perl and a C compiler. [What to install on each system](docs/start/install.md#what-you-need)
For the cable, Windows also needs Apple's Apple Devices app, and Linux needs `usbmuxd`.

An agent that installs `ohand` needs `scripts/install.sh --no-setup`, because the setup waits for a person. [More about the
installation](docs/start/install.md)

## First steps

You need [Tailscale](https://tailscale.com) on the computer and the iPhone, and both on the same Wi-Fi once. The installer
then starts the setup. You can also start it yourself, at any time:

```sh
ohand setup
```

It connects your iPhone and invites your agent. It says one thing at a time, in English or Korean, and goes on by itself when
you have done it. **[First start](docs/start/first-start.md) has all steps on one page.**

The setup was tested only with a pretend iPhone so far.

To try the server for agents without an iPhone, start Tailscale and run `ohand serve --fake`. Then run `ohand invite`
and [give the text to your agent](docs/access.md#invite-an-agent).

## Safety

- `ohand` and the MCP server refuse to act in the apps on your [protected list](docs/access.md#protected-apps), which
  starts with many banking and payment apps. That list does not count through a runner. Only the MCP server needs an
  invitation or approval.
- Run your agent on another computer or as another user than `ohand serve`. Otherwise it can invite itself.
- Anyone with the pairing file can control the iPhone. Keep it like a password.
- A runner has no login either. Never open it to a network you do not control.
- Text on the screen can try to give your agent orders. Confirm messages, payments and account changes yourself.

Read [Safety](docs/safety.md) before you let an agent use it.

## Documentation

**[All pages, in order](docs/README.md):** getting started, guides, reference, safety, and notes for contributors.

## Name

orchard + farmhand: a hand that works the orchard for you.

## License

[MIT](LICENSE). It uses [idevice](https://github.com/jkcoxson/idevice) (MIT). The runner is built from
[WebDriverAgent](https://github.com/appium/WebDriverAgent) (BSD 3-Clause), which is downloaded at build time. This
repository contains only a small patch to it (see [LICENSES](LICENSES)).
