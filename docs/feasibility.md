# 가능성 검증

2026-12-24 기준. 시험할 기기는 iPhone Air, iOS 27.2.1이다.

"직접 확인"은 이 저장소의 코드로 실기기나 시뮬레이터에서 실행해 본 것, "문서로 확인"은 다른 프로젝트의 문서, 이슈, 소스를 읽은 것이다.

## 요약

| 질문 | 답 | 근거 수준 |
| --- | --- | --- |
| 1. idevice로 iOS 27에서 러너를 켤 수 있나 | 될 가능성이 높다 | 문서로만 |
| 2. 케이블을 뽑고 터널을 닫아도 러너가 살아 있나 | **모른다** | 근거가 엇갈림 |
| 3. Tailscale 주소로 접속되나, 잠금과 앱 전환 뒤에도 되나 | 러너는 아직 모른다. **설치 없는 방식은 된다. 셀룰러에서는 Wi-Fi일 때 미리 연 연결만 이어진다** | 직접 확인 |
| 4. 무료 Apple ID로 세 OS에서 서명, 설치, 갱신하는 방법 | Mac은 Xcode, Windows와 Linux는 iloader와 SideStore | 문서로만 |

**구조에 영향을 주는 발견은 두 가지다.**

- iOS 27에는 앱을 설치하지 않고 화면을 찍고 누르는 내장 개발자 서비스가 있고, 케이블 없이 Tailscale로도 된다. 이 방식이면 질문 4가 필요 없다.
- **셀룰러에서는 새로 접속할 수 없지만, Wi-Fi에서 연 연결은 5G로 바뀐 뒤에도 이어진다.** 그래서 PC에 연결을 계속 유지하는 프로그램이 필요하다. 밖에서 연결이 끊기면 Wi-Fi로 돌아올 때까지 다시 열 수 없다. 이 틈이 문제가 되면 러너가 필요하다.

## 설치 없는 방식(A) 실기기 결과

전체 기록은 [observations.md](observations.md)에 있다. Mac에서 시험했다. Windows와 Linux에서는 빌드와 테스트만 확인했고 아이폰은 연결해 보지 않았다.

| 상황 | 결과 |
| --- | --- |
| 케이블 | 상태, 캡처, 누르기, 앱 열기가 된다 |
| 케이블을 뽑고 같은 Wi-Fi, Tailscale 주소 | 위의 모두 된다. Tailscale 중계 서버를 거친 상태에서 캡처에 약 4~9초, 누르기에 약 3~4초 걸렸다 |
| 화면 잠금 | 약 1분 반 동안 접속과 캡처가 계속 됐다. 캡처는 19~25초로 느려졌다. 잠금을 푼 뒤에도 끊기지 않았다. 잠긴 채 누르기는 시험하지 않았다 |
| Wi-Fi를 끄고 셀룰러, 새 연결 | **2분 동안 29번 모두 거부됐다.** 같은 때 Tailscale ping은 됐다 |
| Wi-Fi를 끄고 셀룰러, 미리 연 연결 | **약 3분 동안 캡처와 누르기가 됐다.** 바뀌는 순간 약 1분 멈춘 적이 있다 |
| Wi-Fi를 다시 켬 | 조작 없이 저절로 돌아왔다 |

셀룰러에서 망은 살아 있는데 제어 포트(49152)만 거부한 것으로 보아, iOS가 Wi-Fi가 없을 때 이 포트를 닫는다고 추정한다. 지금 커밋된 `ohand`는 명령마다 새로 접속하므로 셀룰러에서 쓸 수 없다. 연결을 유지하는 기능은 시험용으로만 만들었다.

### 글자 입력

- 키보드 입력은 아이폰에서 고른 자판을 따른다. 한국어 자판에서 `wifi`를 보내면 `쟈랴`가 됐다.
- 붙여 넣기는 한글과 영문이 정확히 들어간다. 하지만 **붙여 넣을 때마다 iOS가 "붙여넣기 허용"을 묻는다.** 네 번 모두 떴고, 사람이 눌러야 들어갔다. `ohand type`은 이 창이 떠도 성공으로 끝난다.
- `ohand`는 이 허용 창을 대신 누르지 않는다. 사람의 확인을 받으려고 iOS가 띄우는 창이기 때문이다.

**무인으로 되는 방법도 찾았다.** 한국어 자판의 키 순서대로 누르고 Control-공백으로 한글과 영문을 바꾸면 "안녕 wifi"가 창 없이 정확히 들어갔다. 다른 문장에서는 공백 하나가 빠졌다. 두 번 시험했다. 이 기능은 [다시 구현할 예정](clean-room.md)이라 커밋된 `ohand`에는 없다.

### 누르기가 빠지는 문제

성공으로 끝났는데 화면에는 반영되지 않는 누르기가 있다. 화면 스트림을 기다리게 고친 뒤에도 셀룰러에서 한 번 빠졌다. **커밋된 코드에 아직 남아 있는 문제다.** 입력에는 응답이 없으므로 에이전트는 누른 뒤 화면을 다시 확인해야 한다.

### 재시동 뒤 자동 복구

**케이블 없이 복구할 수 있지만 커밋된 `ohand`로는 안 된다.** 재시동한 아이폰에서 커밋된 것과 같은 복구 코드가 오류 없이 멈췄다. 고친 시험용 빌드는 71초 만에 개발자 디스크 이미지(DDI)를 올렸다. 올리는 동안 아이폰 잠금이 풀려 있어야 한다. 자세한 것은 [관찰 기록](observations.md#restart)과 [without-ddi.md](without-ddi.md)에 있다.

- 직접 확인: Xcode 없이 idevice로 케이블을 통해 이미지를 올리기, 이미지를 내려받아 PC에 보관하기.
- 못 함: Apple 서버에서 서명을 새로 받아 케이블 없이 올리기.

## 1. 러너 켜기

### 확인한 전제가 하나 다르다

[appium#22636](https://github.com/appium/appium/issues/22636)을 근거로 "RemoteXPC 터널로 켜면 된다"고 생각했지만, 같은 이슈에 **RemoteXPC로 켜도 같은 오류(Code 10300)로 실패했다**는 보고가 있다. 같은 기기에서 `xcodebuild`로는 켜졌다. iOS 27이 아닌 iPadOS 26.6에서 실패한 보고도 있다.

차이는 터널이 아니라 테스트 세션일 수 있다. `xcodebuild`는 프로세스를 띄우고 `testmanagerd`에 세션을 열어 허가까지 받는다. 이것은 추정이며 실기기로 확인해야 한다.

### idevice

- 문서로 확인: `XCUITestService::run`은 `testmanagerd` 연결 두 개를 열고, 러너를 띄우고, 허가한 뒤 테스트를 시작한다. 프로세스만 띄우는 방식이 아니다.
- 문서로 확인, 약한 근거: [idevice#125](https://github.com/jkcoxson/idevice/pull/125) 작성자가 iOS 27 기기에서 러너가 켜진다고 적었다. 병합되지 않은 PR의 댓글이고, 관리자가 검토를 보류했다.
- 못 함: 실기기에서 켜기.

### 세 OS

- 문서로 확인: 터널과 TCP 처리가 모두 프로그램 안에 있어(`create_software_tunnel`) 관리자 권한과 OS별 드라이버가 필요 없다. 기기 연결에는 usbmuxd가 필요하다. macOS에는 들어 있고, Windows는 Apple Devices 앱, Linux는 `usbmuxd` 패키지로 설치한다.
- 직접 확인: macOS에서 빌드와 테스트가 통과했다. Windows와 Linux 빌드는 이 저장소의 CI에서 확인한다. 빌드가 된다는 뜻이지 그 OS에서 아이폰 연결까지 확인했다는 뜻은 아니다.

### go-ios

- 문서로 확인: 같은 `testmanagerd` 순서를 쓴다. [SideTap](https://github.com/ucsandman/SideTap)이 Windows에서 무료 Apple ID와 go-ios로 러너를 쓴다고 적었다.
- 못 함: 실기기 실행. idevice가 실패할 때 시험한다.

## 2. 케이블과 터널을 끊은 뒤

근거가 서로 반대라 실기기 없이는 답할 수 없다.

- 죽을 수 있다는 근거: go-ios는 연결이 끊기면 러너를 명시적으로 종료한다. 러너는 `testmanagerd` 세션에 묶여 있고, 세션은 터널 위에 있다.
- 살 수 있다는 근거: [iCTRL](https://github.com/OpenMinis/iCTRL)은 XCUITest 러너를 **홈 화면에서 직접 눌러** 켜고 PC 없이 계속 돌린다고 적었다. 이때도 DDI는 마운트돼 있어야 한다.

시험할 순서는 다음과 같다. 원인을 구분하려고 나눠서 한다.

1. 케이블을 꽂은 채 `ohand start`만 끝낸다. 러너가 답하면 세션이 끊겨도 산다.
2. 케이블을 뽑는다.
3. 1에서 죽으면 홈 화면에서 러너를 눌러 켜고 다시 본다.

모두 실패하면 러너 방식은 PC와 아이폰의 연결을 계속 유지해야 한다.

## 3. 러너에 Tailscale로 접속

- 문서로 확인: WebDriverAgent는 기본으로 모든 네트워크에서 듣는다. 그래서 `runner/tailscale-only.patch`로 고쳐 빌드한다.
- 직접 확인(iOS 26.5 시뮬레이터): 고친 러너는 Tailscale 주소에서만 답하고 LAN 주소는 거부한다. [자세한 결과](security.md#러너b의-위험)
- 문서로 확인: 러너는 자체 HTTP 서버라 A의 제어 포트와 무관하다. 그래서 셀룰러에서도 될 수 있다. 추정이며, iOS가 셀룰러로 바뀔 때 러너를 끄는지 확인해야 한다.
- 문서로 확인: iCTRL은 화면이 꺼져도 러너가 멈추지 않고 읽기는 된다고 적었다. 잠긴 화면의 암호는 입력하지 못하므로, 잠긴 뒤 앱을 조작하려면 사람이 풀어야 한다.
- 못 함: 실기기에서 Tailscale 주소로 접속하기, 화면 잠금, 앱 전환, 셀룰러로 바뀐 뒤 접속하기.

아이폰의 Tailscale은 VPN이다. iOS는 VPN을 한 번에 하나만 켤 수 있어, 아래의 LocalDevVPN과 동시에 쓸 수 없다.

## 4. 무료 Apple ID

무료 계정에는 정해진 한도가 있다. [Apple 문서](https://developer.apple.com/support/compare-memberships/)에 따르면 앱 ID는 10개, 기기는 3대까지이고 7일 뒤 만료된다. [SideStore 문서](https://docs.sidestore.io/docs/faq)에 따르면 한 기기에 앱을 3개까지 설치할 수 있고 SideStore도 한 개로 센다.

| 어디서 | 처음 설치 | 7일 갱신 |
| --- | --- | --- |
| Mac + Xcode | `scripts/install-runner-macos.sh` | 같은 명령을 다시 실행 |
| Windows, Linux, Mac | [iloader](https://github.com/nab138/iloader)로 SideStore를 설치하고, SideStore로 러너 IPA를 설치 | SideStore가 아이폰에서 갱신 |

알아 둘 점이 세 가지 있다.

- **안쪽 테스트 번들도 서명해야 한다.** 러너 안의 `PlugIns/*.xctest`를 서명하지 않으면 설치는 되지만 켜자마자 꺼진다. SideTap은 Sideloadly가 이것을 빠뜨린다고 적었고, iCTRL은 최신 SideStore는 된다고 적었다. 우리 러너로는 확인하지 못했다.
- **SideStore 갱신에는 LocalDevVPN이 필요하다.** 갱신하는 동안 Tailscale이 끊긴다. 완전 자동 갱신은 기대하기 어렵다.
- **갱신은 사람이 해야 한다.** `ohand`는 Apple ID, 비밀번호, 인증 코드를 받지 않는다. [isideload](https://github.com/nab138/isideload)(MIT)를 넣으면 세 OS에서 직접 서명할 수 있지만 계정 정보를 다뤄야 해서 넣지 않았다.

직접 확인한 것과 못 한 것은 다음과 같다.

- 직접 확인: WebDriverAgent v16.15.3이 Xcode 26.6에서 서명 없이 빌드된다. 앱 바깥쪽 `Frameworks`는 지운다. iOS 17부터는 기기의 XCTest를 써야 하기 때문이다.
- 못 함: 실제 계정으로 서명, 설치, 신뢰, 7일 뒤 갱신. `install-runner-macos.sh install`도 끝까지 실행해 보지 못했다.

## 지금 `ohand`로 확인된 것

| 명령 | A 네이티브 | B 러너 |
| --- | --- | --- |
| `status`, `screen --image`, `tap` | 실기기 | 가짜 서버로 테스트 |
| `open`, `lock` | 실기기 | `open`은 컴파일만, `lock`은 지원 안 함 |
| `type` | 실기기. 붙여넣기 허용을 사람이 눌러야 한다 | 가짜 서버로 테스트 |
| `screen`(글자로 읽기) | 지원 안 함 | 가짜 서버로 테스트 |
| `pair` | 실기기 | 해당 없음 |
| 재시동 뒤 이미지 자동 복구 | **멈춘다.** 고친 시험용 빌드만 실기기에서 됐다 | 해당 없음 |
| `start` | 해당 없음 | 컴파일만 확인 |

`ohand serve`는 가짜 아이폰으로만 확인했다. macOS에서 실제 Tailscale 주소로 열어 같은 컴퓨터의 공식 TypeScript SDK로 로그인, 호출, 토큰 갱신을 했다. 앞에 있는 앱을 아직 확인하지 못해 실기기에서는 화면 읽기와 조작을 모두 막는다. 실기기, 다른 tailnet 기기에서의 접속, Windows의 실제 Tailscale은 아직 확인하지 못했다.

## 오너가 할 일

1. 러너를 시험하려면 Mac에서 아래를 실행하고 직접 서명한다.

   ```sh
   scripts/install-runner-macos.sh prepare com.example.ohand   # 자기만의 ID로 바꾼다
   # 열린 Xcode에서 WebDriverAgentRunner의 Team을 고른다
   scripts/install-runner-macos.sh install
   ```

2. 설정 > 일반 > VPN 및 기기 관리에서 개발자를 신뢰한다.
3. 개발자 이미지를 공개 미러에서 받는 방식을 [그대로 쓸지 정한다](without-ddi.md#where-the-image-comes-from).
