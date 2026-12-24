# Clean-room rules and sources

## Rules

- Implement without reading the source, tests, commits or diffs of similar tools. Do not copy or translate them, and do not add them as dependencies.
- You may use features and behavior confirmed in public user documentation, Apple's official documentation, public standards, and the [observations](observations.md) we made ourselves on our iPhone.
- Anyone who has already seen such source says what they saw. The related part is then written by someone who has not seen it and who gets only the specification.
- Libraries used under their license are not covered by this. That applies to idevice (MIT) and WebDriverAgent (BSD-3).

## Record of source that was read

On 2026-12-24 the first worker read parts of the files below.

| File | Effect |
| --- | --- |
| mh-mobile/RoamRun `Rust/RoamRunDevice/src/lib.rs` | Read before making a command that keeps a connection open. Not committed |
| quern-dev/quern `server/device/ios/coredevice_input.py` | Influenced the wait before input, the decision not to open the screen video, and the order of pressing modifier keys. Not committed |
| cameroncooke/AXe `DeviceServiceDirectory.swift`, sfumato-ai/agent-phone `src/ios-hid.ts` | Only looked at the value of the capture format. No code changed |
| Parts of danielpaulus/go-ios and nab138/isideload | Used only as evidence in documents |

The affected tapping, locking, text input, Korean conversion and keep-connected commands were **not put in the repository.** A worker who has not seen this source makes them again from the observations alone. The code up to `84289b0` was written before the source of RoamRun, quern, AXe and agent-phone was opened.

For DroidPod, only the README, `docs/tools.md` and `docs/security.md` were read.

## What other tools say

We have not confirmed any of this. Keep it apart from the observations.

- RoamRun's change notes: a connection opened on Wi-Fi lasted 1 hour 20 minutes on 5G. If it drops on cellular, it can only be opened again after returning to Wi-Fi.
- A comment in quern: pasting with a virtual keyboard does not show the permission prompt. **On our iPhone it did.**
