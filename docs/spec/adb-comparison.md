# Compared with ADB: what an iPhone can do

**Reading and logs work without the image. Tapping and opening apps need the developer image.** A shell and reading the data of other apps are not possible.

`Confirmed` means only what we tried on a real iPhone. `Assumed` rests on the service being of the older kind that is there with or without the image (`.shim.remote`), or being [a service we assume comes from the image](tap-without-image.md#2-services-without-the-image). The leading `com.apple.` of service names is left out. Every feature needs pairing.

## 1. Confirmed features

| ADB | iPhone | Service | Image | What was confirmed |
| --- | --- | --- | --- | --- |
| `devices` | Works | List of services in the tunnel, `amfi.lockdown`, `mobile.mobile_image_mounter` | Not needed. Confirmed | Read the state of Developer Mode and the image |
| `connect` | Works | Wireless pairing tunnel | Not needed. Confirmed | Connected over Tailscale. New connections are refused on cellular [PR 1] |
| `uiautomator dump` | Works | `accessibility.axAuditDaemon.remoteAXService` | Not needed. Confirmed | Read Calculator and Settings. **Needs Developer Mode** |
| `logcat` | Works | `os_trace_relay` | Not needed. Confirmed | Received logs. Some entries are missing |
| `input tap`, `swipe` | Works | `coredevice.hid.*` | Needed. Assumed | 23 taps, two scrolls [PR 5] |
| `input text` | Works | `coredevice.hid.*` | Needed. Assumed | Typed Korean and English [PR 5] |
| `exec-out screencap` | Works | `coredevice.screencaptureservice` or `displayservice` | Needed. Assumed | Captured the screen [PR 1] [PR 5] |
| `am start` | Works | `coredevice.appservice` | Needed. Assumed | Opened Calculator and Settings [PR 5] |
| The app in front from `dumpsys window` | Works | `instruments.dtservicehub` | Needed. Assumed | Read the app in front correctly [PR 5]. **Needs Developer Mode** |
| Lock state | Works | Not checked | Not checked | Noticed that it was locked [PR 5] |

`[PR 1]` and `[PR 5]` are results that another worker wrote in the pull request descriptions. Those tests ran with the image mounted, so they do not show whether the image is really needed. Which service was used was matched from the code descriptions of idevice.

## 2. Features with a way that we have not checked

| ADB | iPhone | Service | Image |
| --- | --- | --- | --- |
| `input keyevent` | Home, lock and volume buttons | `coredevice.hid.indigo` | Needed. Assumed |
| `pm list packages` | App list | `mobile.installation_proxy` | Not needed. Assumed |
| `install`, `uninstall` | Only installs apps signed for this iPhone | `mobile.installation_proxy` | Not needed. Assumed |
| `push`, `pull` | Photo folder, documents of apps that allow file sharing | `afc`, `mobile.house_arrest` | Not needed. Assumed |
| `reboot` | Restart, shut down | `mobile.diagnostics_relay` | Not needed. Assumed. **A restart removes the image** |
| `am start -d <URL>` | Open an app with a URL | `coredevice.appservice` | Needed. Assumed |
| `am force-stop`, `ps` | Process list and signals to end one | `coredevice.appservice` | Needed. Assumed |
| `shell screenrecord` | Receive the screen stream and save it on the Mac | `coredevice.displayservice` | Needed. Assumed |
| Reading the screen orientation | Portrait and landscape | `springboardservices` | Not needed. Assumed |
| Rotating the screen | Left, right | `coredevice.devicecontrol` | Needed. Assumed |
| Clipboard | Reading and writing | `coredevice.pasteboardservice` | Needed. Assumed |
| `dumpsys battery` | Battery information | `mobile.diagnostics_relay` | Not needed. Assumed |
| `emu geo fix` | Simulated location | `coredevice.locationservice` | Needed. Assumed |
| `settings put` | Only a few, such as appearance, text size and reduced motion | `coredevice.configuration` | Needed. Assumed |
| `bugreport` | Crash logs | `crashreportcopymobile` | Not needed. Assumed |
| `bugreport` | Full diagnostics | `coredevice.diagnosticsservice` | Needed. Assumed |
| `backup`, `restore` | Backup of the whole device | `mobilebackup2` | Not needed. Assumed |
| `tcpdump` | Network capture | `pcapd` | Not needed. Assumed |
| `am instrument` | Run a signed test app | `dt.testmanagerd.remote` | Needed. The name is in the image |

## 3. Features that do not work

| ADB | Reason | Instead |
| --- | --- | --- |
| `shell`, `root`, `su` | iOS does not open a shell. | `ohand shell` is a place to enter our own commands one after another. |
| `run-as`, reading files of other apps | Each app has its own storage. | Read only the documents of apps that allow file sharing. |
| Installing apps without a signature | iOS refuses. | Sign with a developer account. |
| `pm clear`, `pm grant` | We found no matching service. | Delete and reinstall the app, or change it in Settings. |
| Changing any setting with `settings put` | Only a fixed few can be changed. | Control the Settings app through the screen. |

## 4. What works in which state

| State | What works |
| --- | --- |
| Developer Mode on, image present | Everything |
| Developer Mode on, no image | Reading the screen, logs. The features in section 2 that we assume do not need the image |
| Developer Mode off, image present | Capture and opening apps. Reading the screen and checking the app in front do not work [PR 5]. A restart removes the image, and it cannot be mounted again [PR 7] |
| Developer Mode off, no image | Not checked. Reading the screen does not work |

## 5. For the command line

- `ohand screen` and `ohand logs` run without checking the image. They must not wait for the image to be restored.
- `ohand apps` tries `installation_proxy` first. If that works, it can be used without the image.
- `ohand devices` shows Developer Mode and the image separately, because each allows different things.
- The restart command says that the image will be gone and asks for confirmation.
- Full backup and network capture contain a lot of personal information, so we recommend leaving them out of the first version.
