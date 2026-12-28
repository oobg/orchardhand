# Use a runner

The [standard setup](../start/first-start.md) controls apps from a host over Tailscale without installing a runner.
A runner is an optional signed UI test app. Keep its host and test session running.
[Runner Setup](runner-setup.md) is a separate app for checking a button in its own interface.

## Build and install on a Mac

Use the repository's build script with Xcode and a unique bundle identifier.

```sh
scripts/install-runner-macos.sh prepare com.example.ohand
```

In Xcode, select the runner target, open **Signing & Capabilities** and select your team.
With a free Apple ID, choose your Personal Team. Then run the installer.

```sh
scripts/install-runner-macos.sh install
```

On the iPhone, trust the developer under **Settings → General → VPN & Device Management**.
Free provisioning expires after seven days. Rebuild and install again to renew it.
Use your account only in Xcode. See [verification notes](../contributors/verification.md#optional-app-checks)
for the current hardware coverage.

## Start a session

In Tailscale, restrict ports 8100 and 9100 on the iPhone to your trusted host.
Keep the runner private and stop other agent sessions before starting it.

Connect the iPhone by cable. Replace the placeholders with your bundle ID and the iPhone's Tailscale IP.
Keep this command running on the host.

```sh
ohand start <runner-bundle-id> --bind <iphone-tailscale-ip>
```

Without `--bind`, the runner listens only on the iPhone's loopback interface.
Use that mode only for the [local check](runner-setup.md#check-an-already-running-local-runner).

## Use

In another terminal on the host, request [screen elements](../reference/screen-elements.md).

```sh
ohand --runner http://<iphone-tailscale-ip>:8100 screen
```

The runner also supports `status`, `screen --image`, `tap`, `open` and `type`. Use standard setup for `lock`.
If a reply is lost, inspect the screen before trying again. Stop the session on the host when finished.
