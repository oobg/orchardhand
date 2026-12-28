# Runner Setup

Runner Setup is an optional iPhone app. It can press its own button and check an existing local runner.
For other apps, [pair your iPhone with an external host](../start/first-start.md) and keep the host online
over Tailscale. You can skip Runner Setup for normal use.

## Get the app

1. On a Mac, open [RunnerSetup.xcodeproj](../../runner/Setup/RunnerSetup.xcodeproj) in Xcode.
   Use a version that supports your iPhone's OS.
2. Choose your team, a unique bundle identifier and automatic signing in **Signing & Capabilities**.
3. Choose your iPhone as the destination and run the app. Turn on [Developer Mode](../start/connect.md#1-turn-on-developer-mode)
   if prompted. Both checks require a physical iPhone running iOS 27 or later.

A free Apple ID with a [Personal Team](https://developer.apple.com/help/account/basics/about-your-developer-account)
is enough. Rebuild and reinstall after seven days. The [unsigned build](../../.github/workflows/runner.yml)
also needs signing before installation.

## Try one button in this app

Open **Try one button in this app → Allow one press**. After three seconds, the app presses **Add one**
and reads the count again. If the result is unclear, check the count before trying again.

**Stop** cancels a pending press. Leaving the page or switching apps ends the session.
A completed press stays in the count. This check is confined to Runner Setup.

## Check an already running local runner

First [install the runner](runner.md) and start it from the host with `ohand start` and its bundle ID.
Omit `--bind` and `--port`. Keep the host connected throughout the session.

In Runner Setup, choose **Allow one screen check**. The app checks the local runner for a fresh marker
on its own screen and discards the reply. A match confirms only that the runner saw that marker.

Choose **Cancel** or leave the app to stop waiting. Stop the runner separately on the host.

See [app verification notes](../contributors/verification.md#optional-app-checks) for build and device coverage.
