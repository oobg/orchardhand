# Clean-room rules and sources

## Rules

- Implement without reading the source, tests, commits or diffs of similar tools. Do not copy or translate them, and do not add them as dependencies.
- You may use features and behavior confirmed in public user documentation, Apple's official documentation, public standards, and the [observations](observations.md) we made ourselves on our iPhone.
- Anyone who has already seen such source says what they saw. The related part is then written by someone who has not seen it and who gets only the specification.
- Whoever writes a specification may read the WebKit source that Apple publishes. The source, issues and pull request descriptions of similar tools are not used as evidence. Whoever implements it reads only the specification.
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

On the same day another worker wrote the [Web Inspector protocol](spec/web-inspector-protocol.md). That worker does not write the code for it.

| What was read | Effect |
| --- | --- |
| WebKit source and protocol files, `idevice` | Main evidence. The files are listed in the specification |
| Public articles, forum logs, READMEs, issues and pull request descriptions about similar tools | Cited there as R1 to R12. This was before the rule above excluded issues and pull request descriptions, so **treat every statement marked "reported" as unconfirmed** until our iPhone shows it |
| Search summaries about `webinspector.c` of libimobiledevice and of ios-webkit-debug-proxy, one line in another project's design document taken from Appium source, and C examples in a `design.md` | Seen by accident. No source file of these tools was opened, and nothing was taken from them. [Details](spec/web-inspector-protocol.md#what-was-seen-and-not-used) |

The worker who wrote `src/tunnel_tls.rs` had read the source of `idevice` (MIT) for the same connection, so that file is not clean-room work. No code was copied: OpenSSL does the encryption, and the file only sets it up.

For DroidPod, only the README, `docs/tools.md` and `docs/security.md` were read.

## What other tools say

We have not confirmed any of this. Keep it apart from the observations.

- RoamRun's change notes: a connection opened on Wi-Fi lasted 1 hour 20 minutes on 5G. If it drops on cellular, it can only be opened again after returning to Wi-Fi.
- A comment in quern: pasting with a virtual keyboard does not show the permission prompt. **On our iPhone it did.**
