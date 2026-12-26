# Use a runner

A runner is an app on the iPhone that `ohand` calls over HTTP. It lists the visible text, taps and types. `ohand` does all
of that without one too. **It has not been tried on a real iPhone**, only in a simulator and against a pretend one, and
you have to sign it yourself.

To try one button on the iPhone itself, see [Runner Setup](runner-setup.md). It can also check a runner
that you have already started on the iPhone’s loopback address.

Without a runner you need none of this for the usual [computer setup](../start/first-start.md).

## Build and install, from a Mac with Xcode

The runner is [WebDriverAgent](https://github.com/appium/WebDriverAgent) with a small patch. Use this script and not
another build, because the patch limits who can connect.

```sh
scripts/install-runner-macos.sh prepare com.example.ohand   # choose an ID of your own
# in Xcode: target WebDriverAgentRunner > Signing & Capabilities > choose your Team
scripts/install-runner-macos.sh install
```

Then trust the developer on the iPhone, in Settings > General > VPN & Device Management. With a free Apple account the
app expires after 7 days, and you run `install` again.

`ohand` never asks for your Apple account. We have not run `install` to the end yet. The
[feasibility notes](../feasibility.md) describe signing from Windows and Linux, which we only read about.

## Start

Connect the iPhone by cable and keep this running:

```sh
ohand start <runner bundle ID> --bind <iPhone Tailscale IP>
```

**The runner has no login and no encryption of its own. Whoever can reach this address can see and control the iPhone.**
Allow only your computer to reach ports 8100 and 9100 in your Tailscale access rules, and never open them through Funnel.

Without `--bind` it listens on `127.0.0.1` inside the iPhone, which `ohand` cannot reach yet. `--bind 0.0.0.0` is
refused.

## Use

Use the runner's address directly. The client does not follow redirects or retry an input.
If the reply is lost, check the screen before trying again. The iPhone may have acted already.

```sh
ohand --runner http://<iPhone Tailscale IP>:8100 screen
```

It prints one line per element, with a point for `tap`. See [Screen elements](../reference/screen-elements.md).
`status`, `screen --image`, `tap`, `open` and `type` work through a runner too. `lock` does not.
