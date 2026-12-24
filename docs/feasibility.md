# 가능성 검증

2026-12-24 기준. 시험할 기기는 iPhone Air, iOS 27.2.1이다.

**실기기로 아이폰을 조작해 본 적은 아직 없다.** 기기의 개발자 모드가 꺼져 있어 거기서 멈췄다. 아래에서 "직접 확인"은 이 저장소에서 실행해 본 것, "문서로 확인"은 다른 프로젝트의 문서, 이슈, 소스를 읽은 것이다.

## 요약

| 질문 | 답 | 근거 수준 |
| --- | --- | --- |
| 1. idevice로 iOS 27에서 러너를 켤 수 있나 | 될 가능성이 높다 | 문서로만 |
| 2. 케이블을 뽑고 터널을 닫아도 살아 있나 | **모른다.** 위험이 가장 크다 | 근거가 엇갈림 |
| 3. Tailscale 주소로 접속되나, 잠금과 앱 전환 뒤에도 되나 | 접속은 될 가능성이 높다. 잠금 뒤 조작은 안 될 것으로 본다 | 문서로만 |
| 4. 무료 Apple ID로 세 OS에서 서명, 설치, 갱신하는 방법 | Mac은 Xcode, Windows와 Linux는 iloader와 SideStore | 문서로만 |

**구조에 영향을 주는 발견:** iOS 27에는 앱을 설치하지 않고 화면을 찍고 누르는 내장 개발자 서비스가 있다. 된다면 질문 4가 통째로 필요 없어진다. 그래서 러너보다 [먼저 시험한다](#설치-없는-방식).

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

## 3. Tailscale로 접속

- 문서로 확인: WebDriverAgent는 기본으로 모든 네트워크 주소에서 듣고, `USE_IP`로 주소를 고를 수 있다. Tailscale 주소도 그중 하나다.
- 문서로 확인: iCTRL은 화면이 꺼져도 러너가 멈추지 않고 읽기는 된다고 적었다. 잠긴 화면의 암호는 입력하지 못하므로, 잠긴 뒤 앱을 조작하려면 사람이 풀어야 한다.
- 못 함: Tailscale 주소로 접속하기, 화면 잠금과 앱 전환 뒤 접속하기.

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

## 설치 없는 방식

문서로 확인한 내용이다.

- [go-ios#835](https://github.com/danielpaulus/go-ios/pull/835): iOS 26.5 기기는 원격 조작 요청에 "iOS 27.0 이상이 필요하다"고 답했다.
- [mobilerun 문서](https://docs.mobilerun.ai/mobilerun-ios/overview.md): iOS 27부터 서명 없이 터치, 글자 입력, 화면 캡처, 접근성 트리를 지원하고 기본값으로 쓴다. USB 연결을 전제로 설명한다.
- idevice에 화면 캡처, 터치, 키보드 코드가 있다. 접근성 트리 코드는 없다.

남은 질문은 세 가지다.

1. iOS 27.2.1에서 되는가?
2. **케이블 없이 Tailscale로 터널을 열 수 있는가?** 아이폰은 페어링한 컴퓨터를 49152번 포트에서 받는데, Tailscale 주소에서도 받는지 모른다.
3. 재시동으로 DDI가 사라졌을 때 케이블 없이 다시 마운트할 수 있는가?

2가 되면 이 방식이 기본이 되고, 안 되면 러너가 기본이 된다. `ohand`는 두 방식을 같은 인터페이스 뒤에 두었으므로 어느 쪽이 되든 다시 쓰지 않아도 된다.

## 지금 `ohand`로 확인된 것

| 명령 | A 네이티브 | B 러너 |
| --- | --- | --- |
| `status`, `screen --image`, `tap`, `type` | 컴파일만 확인 | 가짜 서버로 테스트 |
| `screen`(글자로 읽기) | 지원 안 함 | 가짜 서버로 테스트 |
| `pair` | 컴파일만 확인 | 해당 없음 |
| `start` | 해당 없음 | 컴파일만 확인 |

DDI 마운트 명령은 아직 없다. Mac에서는 Xcode가 해 주고, 다른 OS에서는 별도 도구가 필요하다.

## 오너가 할 일

1. 아이폰 설정 > 개인정보 보호 및 보안 맨 아래의 개발자 모드를 켜고 재시동한 뒤, 잠금을 풀고 켜기를 누른다.
2. 설치 없는 방식을 시험하는 동안 케이블을 꽂아 두고, 요청할 때 뽑는다.
3. 러너까지 시험하기로 하면 Xcode에 무료 Apple ID를 추가하고 아래를 실행한다.

   ```sh
   scripts/install-runner-macos.sh prepare com.example.ohand   # 자기만의 ID로 바꾼다
   # 열린 Xcode에서 WebDriverAgentRunner의 Team을 고른다
   scripts/install-runner-macos.sh install
   ```

4. 설정 > 일반 > VPN 및 기기 관리에서 개발자를 신뢰한다.
5. 러너를 켠 뒤 화면 잠금과 앱 전환을 직접 해 본다.
