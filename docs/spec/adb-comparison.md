# ADB와 비교: 아이폰에서 되는 일

**읽기와 기록은 이미지 없이 되고, 누르기와 앱 열기는 개발자 이미지가 필요하다.** 셸과 다른 앱의 데이터 읽기는 되지 않는다.

`확인`은 실기기에서 해 본 것만 뜻한다. `추정`은 서비스가 이미지 유무와 상관없이 있는 옛 방식(`.shim.remote`)이거나, [이미지에서 온다고 추정한 서비스](tap-without-image.md#2-이미지-없을-때의-서비스)라는 근거로 적었다. 서비스 이름 앞의 `com.apple.`은 뺐다. 짝짓기는 모든 기능에 필요하다.

## 1. 확인한 기능

| ADB | 아이폰 | 서비스 | 이미지 | 확인한 것 |
| --- | --- | --- | --- | --- |
| `devices` | 됨 | 터널의 서비스 목록, `amfi.lockdown`, `mobile.mobile_image_mounter` | 필요 없음. 확인 | 개발자 모드와 이미지 상태를 읽음 |
| `connect` | 됨 | 무선 짝짓기 터널 | 필요 없음. 확인 | Tailscale로 연결함. 셀룰러에서는 새 연결이 거절됨 [PR 1] |
| `uiautomator dump` | 됨 | `accessibility.axAuditDaemon.remoteAXService` | 필요 없음. 확인 | 계산기와 설정을 읽음. **개발자 모드 필요** |
| `logcat` | 됨 | `os_trace_relay` | 필요 없음. 확인 | 기록을 받음. 빠지는 기록이 있음 |
| `input tap`, `swipe` | 됨 | `coredevice.hid.*` | 필요. 추정 | 23번 누름, 스크롤 두 번 [PR 5] |
| `input text` | 됨 | `coredevice.hid.*` | 필요. 추정 | 한글과 영어를 입력함 [PR 5] |
| `exec-out screencap` | 됨 | `coredevice.screencaptureservice` 또는 `displayservice` | 필요. 추정 | 화면을 캡처함 [PR 1] [PR 5] |
| `am start` | 됨 | `coredevice.appservice` | 필요. 추정 | 계산기와 설정을 엶 [PR 5] |
| `dumpsys window`의 앞 앱 | 됨 | `instruments.dtservicehub` | 필요. 추정 | 앞에 열린 앱을 맞게 읽음 [PR 5]. **개발자 모드 필요** |
| 잠금 상태 | 됨 | 확인 안 함 | 확인 안 함 | 잠긴 것을 알아냄 [PR 5] |

`[PR 1]`과 `[PR 5]`는 다른 작업자가 PR 설명에 적은 결과다. 이미지가 올라온 상태에서 한 시험이므로 이미지가 꼭 필요한지까지 보여 주지는 않는다. 어느 서비스를 썼는지는 idevice의 코드 설명으로 짝지었다.

## 2. 방법은 있지만 확인하지 않은 기능

| ADB | 아이폰 | 서비스 | 이미지 |
| --- | --- | --- | --- |
| `input keyevent` | 홈, 잠금, 음량 단추 | `coredevice.hid.indigo` | 필요. 추정 |
| `pm list packages` | 앱 목록 | `mobile.installation_proxy` | 필요 없음. 추정 |
| `install`, `uninstall` | 이 아이폰에 맞게 서명된 앱만 설치 | `mobile.installation_proxy` | 필요 없음. 추정 |
| `push`, `pull` | 사진 폴더, 파일 공유를 허용한 앱의 문서 | `afc`, `mobile.house_arrest` | 필요 없음. 추정 |
| `reboot` | 재부팅, 끄기 | `mobile.diagnostics_relay` | 필요 없음. 추정. **재부팅하면 이미지가 사라짐** |
| `am start -d <URL>` | 앱에 URL을 넘겨 열기 | `coredevice.appservice` | 필요. 추정 |
| `am force-stop`, `ps` | 프로세스 목록과 끝내기 신호 | `coredevice.appservice` | 필요. 추정 |
| `shell screenrecord` | 화면 전송을 받아 맥에서 저장 | `coredevice.displayservice` | 필요. 추정 |
| 화면 방향 읽기 | 세로와 가로 | `springboardservices` | 필요 없음. 추정 |
| 화면 돌리기 | 왼쪽, 오른쪽 | `coredevice.devicecontrol` | 필요. 추정 |
| 클립보드 | 읽기와 쓰기 | `coredevice.pasteboardservice` | 필요. 추정 |
| `dumpsys battery` | 배터리 정보 | `mobile.diagnostics_relay` | 필요 없음. 추정 |
| `emu geo fix` | 가짜 위치 | `coredevice.locationservice` | 필요. 추정 |
| `settings put` | 화면 모드, 글자 크기, 동작 줄이기 같은 일부만 | `coredevice.configuration` | 필요. 추정 |
| `bugreport` | 충돌 기록 | `crashreportcopymobile` | 필요 없음. 추정 |
| `bugreport` | 전체 진단 자료 | `coredevice.diagnosticsservice` | 필요. 추정 |
| `backup`, `restore` | 기기 전체 백업 | `mobilebackup2` | 필요 없음. 추정 |
| `tcpdump` | 네트워크 기록 | `pcapd` | 필요 없음. 추정 |
| `am instrument` | 서명한 시험 앱 실행 | `dt.testmanagerd.remote` | 필요. 이미지에 이름이 있음 |

## 3. 되지 않는 기능

| ADB | 이유 | 대신 |
| --- | --- | --- |
| `shell`, `root`, `su` | iOS는 셸을 열어 주지 않는다. | `ohand shell`은 우리 명령을 이어서 치는 화면이다. |
| `run-as`, 다른 앱의 파일 읽기 | 앱마다 저장 공간이 나뉘어 있다. | 파일 공유를 허용한 앱의 문서만 읽는다. |
| 서명 없는 앱 설치 | iOS가 거절한다. | 개발자 계정으로 서명한다. |
| `pm clear`, `pm grant` | 해당하는 서비스를 찾지 못했다. | 앱을 지우고 다시 설치하거나 설정에서 바꾼다. |
| `settings put`으로 모든 설정 바꾸기 | 정해진 몇 가지만 바꿀 수 있다. | 설정 앱을 화면으로 조작한다. |

## 4. 상태에 따라 되는 일

| 상태 | 되는 일 |
| --- | --- |
| 개발자 모드 켬, 이미지 있음 | 모두 |
| 개발자 모드 켬, 이미지 없음 | 화면 읽기, 기록. 2절에서 이미지가 필요 없다고 추정한 기능 |
| 개발자 모드 끔, 이미지 있음 | 캡처와 앱 열기. 화면 읽기와 앞 앱 확인은 안 됨 [PR 5]. 재부팅하면 이미지가 사라지고 다시 올릴 수 없음 [PR 7] |
| 개발자 모드 끔, 이미지 없음 | 확인하지 않음. 화면 읽기는 안 됨 |

## 5. 명령줄에 반영할 것

- `ohand tree`와 `ohand logs`는 이미지를 확인하지 않고 실행한다. 이미지를 복구하느라 기다리지 않게 한다.
- `ohand apps`는 `installation_proxy`로 먼저 시험한다. 되면 이미지 없이 쓸 수 있다.
- `ohand devices`는 개발자 모드와 이미지를 따로 보여 준다. 되는 일이 서로 다르다.
- 재부팅 명령은 이미지가 사라진다고 알리고 확인을 받는다.
- 전체 백업과 네트워크 기록은 개인 정보가 많아 첫 버전에 넣지 않기를 권한다.
