# 아이폰 화면 요소 읽기: 통신 규격

**화면 읽기는 화면 전체를 한 번에 보내는 Apple 서비스(9절)로 만든다.** 실기기의 계산기와 설정 첫 화면에서 글자, 종류, 위치를 3초 안에 읽었다. 꺼진 스위치와 검색칸도 구분했다. **개발자 모드는 켜야 하지만 개발자 이미지는 없어도 됐다.**

요소를 하나씩 옮기며 읽는 서비스(3~7절)는 위치를 주지 않았고, 계산기 한 화면에 24.4초가 걸렸다. 두 서비스 모두 개발자 모드를 끄면 쓸 수 없었다.

할 일은 다음과 같다.

1. 이 기능은 개발자 모드를 켠 사람만 쓰는 추가 기능으로 둔다. 9절의 서비스가 RSD 목록에 없으면 화면 읽기를 쓸 수 없다고 알린다.
2. 지원 기능 알림을 먼저 보낸 뒤 화면 자료를 요청한다(9.1절).
3. 터널은 유지하고, 읽을 때마다 서비스 연결만 새로 연다. 끄기를 보내면 기기가 서비스 연결을 닫는다(9.4절).
4. **끝낼 때 반드시 끄기를 보내고, 답이나 연결 종료를 기다린다.** 그러지 않으면 아이폰이 느려진다고 보고됐다(9.4절).
5. 확인하지 못한 값은 `알 수 없음`으로 돌려준다. 거짓이나 빈 사각형으로 채우지 않는다.

조사일은 2026-12-24다.

### 실기기에서 확인한 것

오너의 아이폰 한 대에서 시험했다. 본문에서는 시험을 이렇게 표시한다.

| 표시 | 서비스 | 개발자 모드 | 개발자 이미지 |
| --- | --- | --- | --- |
| `[D1]` | 하나씩 옮기며 읽기 | 켜짐 | 올라가 있다고 전달받음 |
| `[D2]` | 하나씩 옮기며 읽기 | 꺼짐 | 1개 |
| `[D3]` | 화면 전체 읽기 | 켜짐 | 0개 |
| `[D4]` | 화면 전체 읽기와 하나씩 옮기는 서비스의 누르기 | 켜짐 | 0개 |

#### 화면 전체 읽기 [D3]

개발자 모드를 켜고 재부팅한 뒤 케이블 없이 시험했다. 누르기와 이동은 보내지 않았다. iOS 버전은 조회하지 않았다.

| 항목 | 계산기 | 설정 첫 화면 |
| --- | --- | --- |
| 요소 | 24개. 읽은 9번 모두 같음 | 15개. 읽은 6번 모두 같음 |
| 위치 | 24개 모두 화면(420x912) 안에 있고, 버튼이 4열로 고르게 놓임 | 15개 모두 화면 안에 있음 |
| 종류 | 숫자와 연산자는 키보드 키, 위쪽 두 개는 버튼 | 제목, 버튼, 스위치, 검색칸 |
| 켜짐·꺼짐 | 스위치 없음 | 비행기 모드가 스위치로 구분되고 값은 `0` |
| 입력칸 | 없음 | 검색칸 1개를 구분함 |

위치는 읽은 결과와 화면 크기로만 판단했다. 그 자리를 눌러 확인하지는 않았다. 켜진 스위치와 일반 입력칸은 읽지 않았다.

터널 하나를 유지하고 약 5초 간격으로 여섯 번씩 읽은 시간은 다음과 같다.

| 구간 | 계산기 | 설정 첫 화면 |
| --- | --- | --- |
| 첫 회의 터널과 서비스 연결 | 1.5초 | 1.7초 |
| 둘째 회부터 서비스 다시 열기 | 0.10~0.19초 | 0.11~0.75초 |
| 요청한 뒤 글자·위치·종류가 올 때까지 | 1.31~1.35초 | 1.10~1.92초 |
| 요청한 뒤 식별자까지 올 때까지 | 1.84~2.14초 | 1.39~2.89초 |

**초록 테두리는 한 번 확인했고, 그때는 보이지 않았다.** 오너가 계산기를 여섯 번 읽는 도중에 화면을 보고 말했다. 그 뒤에 이어진 계산기 읽기는 확인받지 않았다. 설정 화면을 읽을 때는 오너가 화면을 보지 않아 **확인 안 함**이다.

#### 요소 누르기 [D4]

[D3]과 같은 상태에서 설정 첫 화면의 `일반` 줄을 두 가지 방법으로 한 번씩 눌렀다. **두 번 모두 동작하지 않았다.** 이미지는 올리지 않았다.

| 항목 | 포커스를 옮기지 않고 누름 | 포커스를 옮긴 뒤 누름 |
| --- | --- | --- |
| 대상 확인 | 60번 속성의 `ElementData`로 이름을 묻자 같은 `일반`이 왔다. | `deviceInspectorFocusOnElement:`에 요소를 넣자 그 요소로 포커스가 옮겨졌다. |
| 지원 동작 | 조회하지 않음 | 기기가 `AXAction-2010`, `AXAction-2007`, `AXAction-2006`을 알렸다. |
| 보낸 요청 | `AXAction-2010`. 요소 식별자는 넣지 않음 | 기기가 알려 준 요소와 `AXAction-2010` 설명을 그대로 돌려보냄 |
| 응답 | 235밀리초 뒤 본문 없는 확인 응답 | 234밀리초 뒤 본문 없는 확인 응답 |
| 화면 | 바뀌지 않음. 오너도 확인함 | 다시 두 번 읽었을 때 바뀌지 않음. 오너도 확인함 |
| 초록 테두리 | **확인 안 함** | 한 번 깜빡임. 오너가 봄 |

**본문 없는 확인 응답은 눌렸다는 뜻이 아니다.** 누른 뒤에는 화면을 다시 읽어 확인한다. 동작하지 않은 원인은 모른다. 이미지를 올린 상태나 다른 앱에서는 시험하지 않았다.

#### 개발자 모드를 켰을 때 [D1]

한 번 시험했다. 개발자 모드가 켜져 있었고, 케이블 없이 네트워크 터널의 RSD로 연결했다. 이미지는 올라가 있다고 전달받았으며 시험에서 따로 조회하지 않았다. iOS 버전도 조회하지 않았다.

| 항목 | 결과 |
| --- | --- |
| 연결 | RSD 목록에 `.shim.remote` 서비스가 있었고 `RSDCheckin` 뒤 DTX로 통신했다. |
| 순회 | 표시 끔, 감시 0으로 `처음`과 `다음`이 동작했다. 요소 23개를 읽은 뒤 이미 읽은 요소가 다시 왔다. |
| 글자 | 숫자 0~9와 연산자의 이름을 `Label`로 읽었다. |
| 종류 | 숫자와 연산자는 `키보드 키`, 다른 두 요소는 `버튼`으로 왔다. `Traits` 속성은 세 요소 중 둘에서 정수를 줬고, 하나는 본문 없는 응답이었다. |
| 위치 | `AXFrame`, `AXBounds`, `AXPosition`, `AXSize`, `Frame`은 세 요소에서 모두 본문 없는 응답이었다. |
| 시간 | 이동과 속성 세 개를 차례로 기다리며 읽어 24.4초 걸렸다. 이동만 8.0초였다. |
| 계층 | 첫 요소의 `_AXHierarchyElementsAttribute`는 노드 2개를 줬다. 화면 전체는 아니었다. |
| 초록 테두리 | **표시를 끄라고 먼저 보냈는데도 보였다.** 오너가 화면에서 직접 봤다. |

테두리를 본 시험에서 보낸 순서는 감시 0, 표시 거짓, 제외 요소 거짓, 대상 프로세스 0, 초점 비움, 이동이다. 표시를 켜는 요청은 한 번도 보내지 않았다. 이동 때문에 테두리가 나타난다는 것은 추정이다. 이동을 보내지 않은 [D3]에서는 보이지 않았다. 끝난 뒤 사라지는지는 모른다.

#### 개발자 모드를 껐을 때 [D2]

끄고 재부팅한 뒤 같은 경로로 두 번 시험했고 결과가 같았다.

| 단계 | 결과 |
| --- | --- |
| 기기 상태 | 개발자 모드는 거짓이었다. 개발자 이미지는 1개 올라와 있었다. |
| 짝짓기와 터널 | 끄기 전에 만든 짝짓기로 연결됐다. |
| RSD 목록 | `.shim.remote` 접근성 서비스가 남아 있었다. |
| 서비스 연결 | 포트 연결과 `RSDCheckin`까지 됐다. |
| DTX 인사 | **기기가 한 바이트도 보내지 않고 연결을 닫았다.** |

[D1]과 비교해 RSD 목록에서 `com.apple.accessibility.axAuditDaemon.remoteAXService`와 `com.apple.instruments.dtservicehub`가 빠졌다.

이미지가 올라와 있어도 막혔으므로 이미지가 없는 것이 원인은 아니다. 개발자 모드가 필요하다고 추정한다. 다시 켜자 `remoteAXService`가 목록에 돌아왔고 이미지 없이도 읽혔다. [D3] 하나씩 옮기며 읽는 서비스도 다시 켠 뒤 이미지 없이 연결됐다. [D4] USB 경로는 시험하지 않았다.

## 1. 읽을 수 있는 정보

이 절의 판정은 요소를 하나씩 옮기며 읽는 서비스에 대한 것이다. 화면 전체를 보내는 서비스는 9절에 있다.

| 필요한 정보 | 판정 | 근거와 한계 |
| --- | --- | --- |
| 글자 | 가능 | `Label` 속성과 음성 안내 문장으로 온다. [D1] [C1] [G1] |
| 값 | 가능 (iOS 27 미확인) | `Value` 속성으로 온다. [C1] |
| 종류 | 가능 | `TraitsHumanReadable`이 사람이 읽는 특성 이름의 목록을 준다. 기록에서는 영어가 아닌 언어로 왔으므로 문자열을 고정값과 비교하면 안 된다. `Traits` 속성은 정수를 주기도 한다. 언어와 무관한 판정에 쓸 수 있을 것으로 추정하지만 각 비트의 뜻은 확인하지 않았다. [D1] [C1] |
| 위치 | 일반적인 방법 없음 | 실기기에서 위치 후보 속성 다섯 개가 모두 값을 주지 않았다. [D1] iOS 18.4.1에서도 그중 네 개가 같았다고 보고됐다. 감사 결과에는 사각형이 있지만 문제가 발견된 요소만 나온다. [G2] |
| 켜짐·꺼짐 | 모름 | 스위치를 읽은 기록이 없다. Apple의 공개 특성에는 `selected`, `notEnabled`와 iOS 17부터 쓰는 `toggleButton`이 있지만, 이 서비스의 응답에 나타나는지는 모른다. [A3] [A4] |
| 입력칸 여부 | 모름 | 입력칸을 읽은 기록이 없다. Apple이 공개한 특성 목록에도 일반 입력칸을 뜻하는 항목이 없다. 검색칸 특성만 있다. [A3] |

### 질문별 답

| 질문 | 답 |
| --- | --- |
| 하나씩 옮겨 가며 읽는 방식뿐인가? | 이 서비스에서는 그렇다. 화면 전체를 보내는 별도 서비스가 있다(9절). 계층 속성은 물어본 요소와 그 하위 요소를 줬다. 화면 전체를 주는 요소가 있는지는 모른다. [D1] 뜻을 모르는 메서드도 남아 있다(5.5절). |
| 위치와 종류를 한꺼번에 받을 수 있나? | 이 서비스에서는 찾지 못했다. 9절의 서비스는 함께 보낸다. [D3] 감사는 여러 요소의 위치를 한 번에 주지만 문제가 있는 요소만 담고, 종류는 담지 않는다. |
| 읽는 동안 아이폰에 표시가 나타나나? | 표시 기능을 켜면 나타난다. Apple 문서는 선택한 요소가 iOS 앱에서 초록색으로 강조된다고 설명한다. [A2] **표시를 끄는 메시지를 먼저 보내고 순회해도 초록 테두리가 보였다.** [D1] 숨기는 방법은 모른다. |
| 개발자 모드가 필요한가? | 필요한 것으로 추정한다. 끈 상태에서는 이미지가 올라와 있어도 DTX 인사 중에 연결이 닫혔다. [D2] |
| 개발자 이미지가 필요한가? | 연결과 이름 조회에는 필요 없었다. [D4] 순회에 필요한지는 모른다. 9절의 서비스는 이미지 없이 됐다. [D3] 허용된 자료의 시험은 이미지를 먼저 올린 환경에서 돌거나, 이미지 유무를 적지 않았다. |

## 2. 출처와 확실한 정도

본문의 대괄호 표시는 아래 출처를 가리킨다. go-ios와 idevice의 코드와 기록은 아래 두 커밋에서 읽었다. Q1부터 T1까지는 9절에서만 쓰며, 공개된 설명 글만 읽었다. 커밋 설명을 인용한 G7~G9는 표에 SHA를 따로 적었다.

- go-ios: `danielpaulus/go-ios`, MIT, `abba4dfcc5a0d8235ada81a720b586ede981cc70`
- idevice: `jkcoxson/idevice`, MIT, `49e95846aede47a819177fcd51fcfbf92f1087a1`

| 표시 | 레포 또는 발행처 | 파일 또는 주소 |
| --- | --- | --- |
| G1 | go-ios | `ios/accessibility/accessibility_control.go`, `ios/accessibility/accessibility.go` |
| G2 | go-ios | `ios/accessibility/ax_audit.go` |
| G3 | go-ios | `ios/connect.go`, `ios/startservice.go` |
| G4 | go-ios | `ios/rsd.go`, `ios/rsd_test.go` |
| G5 | go-ios | `ios/dtx_codec/`의 `dtxmessage.go`, `encoder.go`, `decoder.go`, `fragmentdecoder.go`, `dtxprimitivedictionary.go`, `channel.go`, `lz4decompress.go` |
| G6 | go-ios | `test/e2e/tunnel/accessibility_test.go`, `test/e2e/tunnel/helpers_test.go`, `test/e2e/preios17/main_test.go`, `test/e2e/harness/harness.go` |
| G7 | go-ios | 커밋 `adbbd660e85b5fb442812cf52ebe6c1ab56d24b2`의 설명 (`ios/accessibility/accessibility_control.go`) |
| G8 | go-ios | 커밋 `fe75af0a56e8c866f70a29e2a468b84b986f6d64`의 설명 (`ios/accessibility/accessibility_control.go`) |
| G9 | go-ios | 커밋 `4e3a9281808797a1fd4b6b061b0a5f7fcb34670f`의 설명 (`ios/accessibility/ax_audit.go`) |
| G10 | go-ios | `main.go` |
| C1 | go-ios | 통신 기록 `ios/dtx_codec/fixtures/accesibility-inspector-dump-to-device-1.bin`, `accesibility-inspector-dump-from-device-1.bin` |
| C2 | go-ios | 응답 기록 `ios/dtx_codec/fixtures/broken-message-from-ax-1.bin` |
| C3 | go-ios | 보관 객체 기록 `ios/nskeyedarchiver/fixtures/nsvalue.bin` |
| C4 | go-ios | 응답 기록 `ios/dtx_codec/fixtures/nsnull.bin` |
| I1 | idevice | `idevice/src/services/dvt/message.rs` |
| I2 | idevice | `idevice/src/xpc/mod.rs`, `idevice/src/services/rsd.rs` |
| I3 | idevice | `idevice/src/lib.rs` |
| Q1 | quern-dev/quern, Apache-2.0 | <https://github.com/quern-dev/quern/issues/664>, <https://github.com/quern-dev/quern/issues/668> |
| Q2 | quern-dev/quern, Apache-2.0 | <https://github.com/quern-dev/quern/issues/669> |
| P1 | DIYgod/pinky, Apache-2.0 | <https://github.com/DIYgod/pinky/issues/283>, <https://github.com/DIYgod/pinky/pull/284> |
| P2 | DIYgod/pinky, Apache-2.0 | <https://github.com/DIYgod/pinky/issues/285>, <https://github.com/DIYgod/pinky/pull/286> |
| R1 | Derrors/iphone-control, MIT | <https://github.com/Derrors/iphone-control/issues/416>, <https://github.com/Derrors/iphone-control/issues/152> |
| S1 | mrgnhnt96/slate, MIT | <https://github.com/mrgnhnt96/slate/pull/72> |
| H1 | HyunSeob/iphone-cli, MIT | <https://github.com/HyunSeob/iphone-cli> README |
| M1 | minpeter/agent-iphone, AGPL-3.0, 사실만 확인 | <https://github.com/minpeter/agent-iphone> README, <https://docs.rs/agent_iphone_protocol> 설명 글 |
| K1 | JosssphZhou/poki, AGPL-3.0, 사실만 확인 | <https://github.com/JosssphZhou/poki/pull/360> |
| T1 | TurnOver-For-Mac/turnover, GPL-3.0, 사실만 확인 | <https://github.com/TurnOver-For-Mac/turnover/issues/191> |
| A1 | Apple | <https://developer.apple.com/documentation/accessibility/performing-accessibility-audits-for-your-app> |
| A2 | Apple | <https://developer.apple.com/documentation/accessibility/inspecting-the-accessibility-of-screens> |
| A3 | Apple | <https://developer.apple.com/documentation/uikit/uiaccessibilitytraits> |
| A4 | Apple | <https://developer.apple.com/documentation/uikit/uiaccessibilitytraits/togglebutton> |
| A5 | Apple | <https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device> |

확실한 정도는 이렇게 나눈다.

- **관찰**: Accessibility Inspector와 기기가 주고받은 기록을 직접 해독해 확인했다. C1은 2020년 8월, 접근성 API 버전 20의 기록이다. 오래된 자료라 지금도 같다고 볼 수 없다.
- **보고**: 라이브러리의 코드나 설명, 공개된 글에 있다. 직접 재현하지 않았다.
- **문서**: Apple 공식 문서에 있다.
- **추정**: 이름이나 값에서 미루어 본 것이다. 구현의 전제로 삼지 않는다.
- **모름**: 근거가 없다.

**별도 표시가 없으면 모든 항목은 iOS 27에서 미확인이다.** go-ios와 idevice에서 iOS 27을 직접 언급한 사실은 두 가지뿐이다. 9절의 iOS 버전은 그 절에 따로 적었다.

1. 선택 모드가 켜져 있으면 터치가 앱에 전달되지 않는다(5.2절). [G1] [G7]
2. iOS 27.2부터 RSD 연결 인사를 여러 번 할 때의 동작이 달라졌다(3.2절). [G4] [I2]

idevice에는 이 접근성 서비스를 다루는 코드가 없다. 메시지 틀과 연결 과정을 대조하는 데만 썼다.

## 3. 서비스에 연결하기

서비스 이름은 `com.apple.accessibility.axAuditDaemon.remoteserver`다. (보고) [G1]

### 3.1 lockdown 경로

go-ios는 iOS 17 이후에도 이 경로로 접근성 서비스에 붙으며, 개발자가 iOS 18.4.1에서 감사 기능을 검증했다고 적었다. (보고) [G3] [G6] [G9]

1. 이미 페어링된 기기와 lockdown 세션을 연다.
2. lockdown에 `Request`가 `StartService`, `Service`가 위 서비스 이름인 요청을 plist로 보낸다. `Label`에는 클라이언트 이름을 넣는다.
3. 응답에서 `Port`와 `EnableServiceSSL`을 읽는다. 실패하면 `Error`에 이유 문자열이 온다.
4. 받은 포트로 새 연결을 연다.
5. `EnableServiceSSL`이 참이면 페어링 인증서로 TLS 핸드셰이크를 한다. 이 서비스는 **핸드셰이크만 TLS로 하고, 그 뒤 데이터는 같은 연결에서 암호화하지 않은 채 주고받는다.** (보고) [G3]
6. 바로 4절의 DTX 메시지를 시작한다.

iOS 27에서도 핸드셰이크 뒤에 평문으로 돌아가는지는 미확인이다.

### 3.2 RSD 경로

iOS 17.0.3 기기의 서비스 목록 예시에 `com.apple.accessibility.axAuditDaemon.remoteserver.shim.remote`가 있다. 요구 권한은 `com.apple.mobile.lockdown.remote.trusted`다. 포트는 고정값이 아니므로 매번 목록에서 읽는다. (보고) [G4]

이름이 `.shim.remote`로 끝나는 서비스에 붙는 일반 절차는 다음과 같다. (보고) [G3] [G4] [I3]

1. 신뢰된 터널을 열고 RSD 서비스 목록에서 포트를 찾는다.
2. 그 포트에 TCP로 연결한다.
3. `Request`는 `RSDCheckin`, `ProtocolVersion`은 문자열 `2`, `Label`은 클라이언트 이름인 plist를 보낸다.
4. plist 두 개를 차례로 받는다. 첫째의 `Request`는 `RSDCheckin`, 둘째의 `Request`는 `StartService`다. 둘째에는 답하지 않는다.
5. 이후 서비스 고유 통신을 시작한다.

실기기에서는 체크인 뒤 TLS 없이 곧바로 DTX로 통신했다. [D1]

iOS 27.2의 RSD 변화는 두 라이브러리의 설명이 다르다.

| 출처 | 관찰한 문제 | 대응 |
| --- | --- | --- |
| go-ios [G4] | 호스트 쪽 인사를 추가로 보낼 때마다 서비스가 새 포트로 옮겨 가고, 그 RSD 연결이 닫히면 포트도 닫힌다. | 터널마다 호스트 인사를 한 번만 보낸다. 이후에는 목록만 받는다. |
| idevice [I2] | 앞선 연결과 다른 UUID로 인사하면 광고된 서비스가 모두 닫힌다. | 같은 터널의 모든 연결이 같은 UUID를 쓴다. |

어느 설명이 맞는지는 미확인이다. 호스트 인사를 한 번만 보내고 UUID도 고정하면 두 조건을 모두 지킬 수 있다.

### 3.3 개발자 이미지와 개발자 모드

- go-ios는 `StartService` 실패 메시지에 개발자 이미지를 올렸는지 묻는 문구를 붙인다. 모든 서비스에 공통으로 붙으므로 이 서비스에 이미지가 필요하다는 증거는 아니다. [G3]
- go-ios의 접근성 실기기 시험은 iOS 17 전후 모두 시작할 때 이미지를 올리려고 시도한다. 이미지 없이 되는지는 보여 주지 않는다. [G6]
- 3.2절의 서비스 목록만으로도 이 서비스가 iOS에 들어 있는지, 이미지가 제공하는지 구분할 수 없다. [G4]

따라서 개발자 이미지가 필요한지는 **모름**이다. 개발자 모드는 이미지와 별개의 설정이며, 필요한 것으로 **추정**한다. [D2]

## 4. DTX 메시지

이 서비스는 DTX 메시지로 원격 메서드를 부른다. 별도 채널을 요청하지 않고 처음부터 있는 **0번 채널**만 쓴다. (관찰, 보고) [C1] [G1]

### 4.1 바이트 배치

메시지는 메시지 헤더, 본문 헤더, 인자 영역, 본문 순서로 이어진다. 인자가 없으면 인자 영역을 생략한다. 아래 정수는 모두 리틀 엔디언이다. (관찰, 보고) [C1] [G5] [I1]

**메시지 헤더, 32바이트**

| 위치 | 크기 | 뜻 |
| --- | --- | --- |
| 0 | 4 | 시작 표시. 전송되는 바이트 순서로 `79 5B 3D 1F` |
| 4 | 4 | 헤더 길이. 32 |
| 8 | 2 | 조각 번호. 0부터 시작 |
| 10 | 2 | 전체 조각 수. 나누지 않았으면 1 |
| 12 | 4 | 이 헤더 뒤에 오는 길이 |
| 16 | 4 | 메시지 번호 |
| 20 | 4 | 대화 순번. 요청은 0, 그 응답은 1 |
| 24 | 4 | 채널 번호. 이 서비스는 0 |
| 28 | 4 | 응답이 필요하면 1, 아니면 0 |

**본문 헤더, 16바이트**

| 위치 | 크기 | 뜻 |
| --- | --- | --- |
| 0 | 4 | 메시지 종류. 4.2절 참고 |
| 4 | 4 | 인자 영역 길이. 인자 헤더 16바이트를 포함. 없으면 0 |
| 8 | 4 | 인자 영역과 본문을 더한 길이 |
| 12 | 4 | 플래그. C1에서는 모두 0 |

idevice는 본문 헤더의 첫 4바이트를 종류 1바이트와 나머지 3바이트로 나눠 읽는다. 종류가 255 이하이고 나머지가 0이면 두 해석의 결과가 같다. [I1]

**인자 헤더, 16바이트**

| 위치 | 크기 | 뜻 |
| --- | --- | --- |
| 0 | 4 | 가장 낮은 바이트가 `F0`인 값. C1에는 496, 1008, 2032 등이 나온다. 두 라이브러리는 보낼 때 496을 쓴다. |
| 4 | 4 | C1에서는 모두 0 |
| 8 | 8 | 이어지는 인자 항목 전체의 길이 |

받을 때 첫 값을 496으로 고정해 검사하면 안 된다. go-ios는 위치 8의 길이를 4바이트 길이와 0으로 채운 4바이트로 읽는다. 관찰된 크기에서는 결과가 같다.

**인자 항목**은 키와 값이 번갈아 나온다. 키는 항상 빈 값이고, 값의 순서가 메서드 인자의 순서다. 각 항목은 4바이트 형식 번호로 시작한다.

| 형식 번호 | 뒤에 오는 값 |
| --- | --- |
| `0x0A` | 없음. 키 자리에 쓴다. |
| `0x01` | 4바이트 길이와 문자열 |
| `0x02` | 4바이트 길이와 바이트열 |
| `0x03` | 4바이트 정수 |
| `0x06` | 8바이트 정수 |
| `0x09` | 8바이트 실수. idevice에만 나온다. [I1] |

접근성 서비스의 인자는 하나하나를 `NSKeyedArchiver` 바이너리 plist로 만든 뒤 `0x02` 항목에 넣는다. 정수와 참·거짓도 같은 방식으로 넣는다. 메서드 이름도 문자열을 보관 객체로 만들어 본문에 넣는다. (관찰) [C1]

### 4.2 메시지 종류와 응답

| 종류 | 뜻 | 확실한 정도 |
| --- | --- | --- |
| `0x0` | 본문이 없는 확인 응답. 속성에 값이 없을 때도 온다. | 관찰 [C1] |
| `0x2` | 메서드 호출. 기기가 보내는 알림도 이 형식이다. | 관찰 [C1] |
| `0x3` | 본문에 반환값이 있는 응답 | 관찰 [C1] |
| `0x4` | 오류 응답. 본문에 오류 객체가 올 수 있다. | 보고 [G5] |
| `0x0707` | LZ4로 압축한 메시지 | 보고. 접근성 기록에는 없다. [G5] |

- **응답은 메시지 번호가 같고 대화 순번이 1 이상인 메시지다.** 대화 순번이 0이면 번호가 같아도 기기가 새로 보낸 호출이다. 양쪽이 번호를 따로 매기므로 실제로 겹친다. C1에서는 호스트의 16번 요청에 대한 응답과 기기가 보낸 16번 알림이 함께 나온다. (관찰) [C1]
- 응답 사이에 알림이 끼어들 수 있으므로 도착 순서로 짝을 맞추지 않는다. (관찰) [C1]
- 기기가 보낸 메시지의 응답 필요 값이 1이면 `0x0` 종류로 답한다. 메시지 번호와 채널은 그대로 두고 대화 순번만 1 늘린다. (보고) [G5] C1의 접근성 알림은 모두 응답이 필요 없었다.
- 조각으로 나뉜 메시지의 첫 조각은 32바이트 헤더뿐이고, 그 길이 칸이 합친 뒤의 길이를 뜻한다. 이후 조각은 각자의 헤더와 데이터 일부를 담는다. 마지막 조각까지 이어 붙인 뒤 4.1절대로 해석한다. (보고) [G5] C1에는 나뉜 메시지가 없다.

### 4.3 값의 포장

**포장 여부는 메시지마다 다르다.** 5절과 6절의 표에서 `그대로`인 값은 포장하지 않고 보관 객체로만 만든다. `포장`인 값은 `ObjectType`과 `Value` 두 키를 가진 사전으로 감싼다. (관찰) [C1]

- `ObjectType`이 `passthrough`이면 `Value`가 실제 값이다.
- `ObjectType`이 `AXAudit`으로 시작하고 `_v1`로 끝나면 이름이 붙은 객체다. 이때 `Value`는 다시 `passthrough` 포장이고, 그 안의 사전에 필드가 있다.
- 필드 값도 각각 포장된다. 목록 안의 항목도 마찬가지다.

이름 붙은 객체 하나를 보내려면 다음처럼 세 겹이 된다.

```text
이름 붙은 객체 포장
└─ passthrough 포장
   └─ 필드 사전
      └─ 필드마다 passthrough 포장 또는 다른 이름 붙은 객체
```

객체의 필드를 적은 표에서는 필드마다 붙는 포장을 생략한다. 모르는 `ObjectType`과 필드는 오류로 처리하지 말고 보존하는 편이 안전하다.

## 5. 화면 요소 읽기

### 5.1 시작과 기능 확인

2~5번은 응답 필요로 보낸다. (관찰) [C1]

| 순서 | 메서드 | 인자 | 반환값 | 뜻 |
| --- | --- | --- | --- | --- |
| 1 | `_notifyOfPublishedCapabilities:` | 사전, 그대로 | 기다리지 않음 | 양쪽이 각자 지원 기능을 알린다. |
| 2 | `deviceCapabilities` | 없음 | 문자열 목록, 그대로 | 기기가 지원하는 메서드 이름 |
| 3 | `deviceApiVersion` | 없음 | 정수, 그대로 | 접근성 API 버전. C1은 20 |
| 4 | `deviceInspectorCanNavWhileMonitoringEvents` | 없음 | 참·거짓, 그대로 | 이벤트 감시 중 순회할 수 있는지. C1은 거짓 |
| 5 | `deviceInspectorSupportedEventTypes` | 없음 | 정수, 그대로 | 지원하는 감시 종류. C1은 2 |

1번 사전의 키는 기능 이름, 값은 정수다. 양쪽 모두 `com.apple.private.DTXConnection`을 1, `com.apple.private.DTXBlockCompression`을 2로 알렸다. 기기는 `com.apple.accessibility.axAuditDaemon.protocolVersion`도 157로 알렸다. 이 값은 3번의 API 버전과 다른 값이다.

go-ios는 API 버전 21이 iOS 15에 해당한다고 적었다. iOS 27의 버전은 미확인이다. (보고) [G2]

읽기에 쓰려는 메서드가 2번 응답에 있는지 먼저 확인한다. C1의 목록에는 이 문서가 다루는 순회, 속성 조회, 표시 제어 메서드가 모두 있었다.

### 5.2 화면 상태를 바꾸는 메시지

아래 메시지는 모두 응답을 요구하지 않는다. (관찰) [C1]

| 메서드 | 인자 | 뜻 |
| --- | --- | --- |
| `deviceSetAuditTargetPid:` | 정수, 그대로 | 검사할 프로세스. Inspector가 기기를 고른 뒤 0을 보냈다. 0이 맨 앞의 앱을 뜻한다는 것은 추정이다. |
| `deviceInspectorShowIgnoredElements:` | 참·거짓, 그대로 | 접근성에서 제외된 요소를 보일지. Inspector는 거짓을 보냈다. |
| `deviceInspectorSetMonitoredEventType:` | 정수, 그대로 | 0은 감시 끔, 2는 손가락으로 요소를 고르는 선택 모드 |
| `deviceInspectorShowVisuals:` | 참·거짓, 그대로 | 기기 화면의 강조 표시를 켜거나 끔. 거짓을 보내도 순회 중에는 테두리가 보였다. [D1] |
| `deviceInspectorFocusOnElement:` | `NSNull`은 그대로, 요소는 포장 | `NSNull`은 초점을 비운다. 포장한 요소를 넣으면 초점이 그 요소로 옮겨진다. [D4] |
| `deviceInspectorPreviewOnElement:` | `NSNull`은 그대로, 요소는 포장 | 요소를 미리 강조하거나 해제하는 것으로 추정 |
| `deviceHighlightIssue:` | 빈 사전, 그대로 | 감사 문제의 강조를 해제하는 것으로 추정 |
| `deviceSetAppMonitoringEnabled:` | 참·거짓, 그대로 | 앱 상태와 접근성 변경 알림을 켜거나 끔 |

지켜야 할 점이 두 가지 있다.

- **iOS 27에서 선택 모드가 켜져 있으면 터치는 검사 초점을 옮기는 데 쓰이고 앱에 전달되지 않는다.** 터치를 보내기 전에 감시 종류를 0으로 바꾼다. (보고) [G1] [G7]
- 앱 감시를 켠 채 두면 기기가 연결되어 있는 동안 알림이 계속 온다. 읽기에 꼭 필요하다는 근거는 없다. 켰다면 끝낼 때 거짓을 보낸다. (보고) [G8]

### 5.3 요소 하나씩 옮기기

`deviceInspectorMoveWithOptions:`를 응답 없이 보내고, 결과는 `hostInspectorCurrentElementChanged:` 알림으로 받는다. (보고) [G1] C1의 기능 목록에 메서드 이름은 있지만 실제 호출은 기록되지 않았다. 아래 인자로 실기기에서 동작했다. [D1]

인자는 `passthrough`로 포장한 사전 하나다. 사전의 필드도 각각 `passthrough`로 포장한다.

| 필드 | 형식 | go-ios가 쓰는 값 | 뜻 |
| --- | --- | --- | --- |
| `direction` | 32비트 정수 | 아래 표 | 옮길 방향 |
| `allowNonAX` | 참·거짓 | 거짓 | 접근성 요소가 아닌 것을 허용할지로 추정 |
| `includeContainers` | 참·거짓 | 참 | 묶음 요소를 포함할지로 추정 |

| `direction` | 이동 |
| --- | --- |
| 3 | 이전 |
| 4 | 다음 |
| 5 | 처음 |
| 6 | 마지막 |

다른 방향 값의 뜻은 모른다.

Apple 문서는 Inspector의 순회가 VoiceOver 같은 기능이 쓰는 순서를 따른다고 설명한다. 자동 재생은 현재 요소에서 화면 끝까지 반복해 이동한다. (문서) [A2] 실기기의 계산기에서는 마지막 요소 다음에 이미 읽은 요소가 왔다. [D1] 다른 화면에서도 같은지는 모르므로, 무응답과 같은 요소의 반복도 끝으로 처리한다. 화면 밖으로 스크롤된 요소까지 나오는지, 초점이 옮겨지면서 앱이 스크롤되는지도 모른다.

감시와 순회를 함께 쓸 수 있는지는 자료가 엇갈린다. C1의 기기는 불가능하다고 답했지만, go-ios의 예제는 감시 종류 2를 켠 뒤 `다음`을 보낸다. (보고) [G10] 실기기에서는 감시 종류 0으로 순회할 수 있었다. [D1]

**`hostInspectorCurrentElementChanged:` 알림**의 인자는 포장된 `AXAuditInspectorFocus_v1` 하나다. (관찰) [C1]

| 필드 | 뜻 |
| --- | --- |
| `ElementValue_v1` | 현재 요소인 `AXAuditElement_v1`. **초점이 비어 있으면 이 필드 자체가 없다.** |
| `SpokenDescriptionValue_v1` | 음성 안내 문장. 초점이 비면 빈 문자열 |
| `CaptionTextValue_v1` | 자막용 문장. C1에서는 음성 안내 문장과 같았다. |
| `InspectorSectionsValue_v1` | 조회할 수 있는 속성을 구역별로 담은 `AXAuditInspectorSection_v1` 목록 |

`AXAuditElement_v1`의 필드는 다음과 같다.

| 필드 | 뜻 |
| --- | --- |
| `PlatformElementValue_v1` | 요소를 가리키는 바이트열. C1에서는 20바이트였다. 내용을 해석하거나 길이를 고정하지 않는다. |
| `AccessibilityIdentifier_v1` | 앱이 지정한 식별자. 고유하다는 보장은 없다. |

`PlatformElementValue_v1`을 연결이 끊긴 뒤에도 쓸 수 있는지는 모른다. go-ios는 같은 세션 안에서 쓰는 것으로 설명한다. (보고) [G2]

`AXAuditInspectorSection_v1`은 `IdentifierValue_v1`, `TitleValue_v1`, `ElementAttributesValue_v1`을 담는다. 마지막 필드는 5.4절의 속성 설명 목록이다. C1의 구역은 다음과 같았다.

| 구역 식별자 | 들어 있는 속성 |
| --- | --- |
| `iOS_Basic_v1` | `Label`, `Value`, `TraitsHumanReadable`, `Identifier` |
| `iOS_Actions_v1` | 요소가 지원하는 동작. 읽기에는 필요 없다. |
| `iOS_Element_v1` | `ElementClassName`, `ElementMemoryAddress`, `ElementViewControllerClassName` |
| `iOS_Hierarchy_v1` | `_AXHierarchyElementsAttribute` |

음성 안내 문장은 글자, 값, 특성이 한 문장으로 합쳐진 형태였다. 나눠서 해석하지 말고 필드별로 따로 조회한다.

### 5.4 속성 읽기

`deviceElement:valueForAttribute:`를 응답 필요로 보낸다. 첫 인자는 알림에서 받은 `AXAuditElement_v1`, 둘째 인자는 `AXAuditElementAttribute_v1`이다. 두 인자와 반환값은 모두 포장한다. (관찰) [C1]

| `AXAuditElementAttribute_v1` 필드 | 형식 | 뜻 |
| --- | --- | --- |
| `AttributeNameValue_v1` | 문자열 | 조회할 속성 이름 |
| `HumanReadableNameValue_v1` | 문자열 | 화면에 보일 이름 |
| `ValueTypeValue_v1` | 정수 | 값의 종류. C1에서는 일반 속성 2, 동작 1, 개발용 속성 256 |
| `PerformsActionValue_v1` | 참·거짓 | 동작인지 |
| `SettableValue_v1` | 참·거짓 | 바꿀 수 있는지 |
| `DisplayAsTree_v1` | 참·거짓 | 나무 구조로 보일지. 계층 속성만 참이었다. |
| `DisplayInlineValue_v1` | 참·거짓 | 한 줄로 보일지. 특성만 참이었다. |

Inspector는 알림에 온 속성 설명을 모두 채워 돌려보냈다. go-ios는 `AttributeNameValue_v1` 하나만 보내 `Label`과 `Identifier`를 조회한다. [C1] [G1] iOS 27에서는 알림에 온 설명을 그대로 돌려보내는 방식부터 시험한다.

C1의 응답은 다음과 같았다. 기록이 중간에 끝나 답을 확인하지 못한 요청이 많다. **짝이 되는 응답이 없는 것을 `값 없음`으로 읽으면 안 된다.**

| 속성 | 응답 형식 |
| --- | --- |
| `Label` | 문자열 |
| `Value` | 문자열 |
| `TraitsHumanReadable` | 문자열 목록. 항목도 각각 포장된다. |
| `Identifier` | 문자열 |
| `ElementClassName`, `ElementMemoryAddress`, `ElementViewControllerClassName` | 본문 없는 `0x0` 응답 |
| `_AXHierarchyElementsAttribute` | `AXAuditNode_v1`. 하위 노드는 `ChildrenValue_v1`에 목록으로 담긴다. [D1] |
| `Traits` | 정수. C1에는 없고 실기기에서 확인했다. [D1] |

다른 기록에는 `passthrough` 안에 `NSNull`이 든 응답도 있다. 값이 없는 응답으로 `0x0`과 `NSNull`을 모두 받아들여야 한다. (관찰) [C1] [C4] 단, C4가 어떤 요청의 응답인지는 알 수 없다.

위 기록에서 조회한 요소는 하나뿐이다. 스위치나 입력칸에서 같은 형식이 오는지는 미확인이다.

### 5.5 한꺼번에 읽을 가능성

C2에는 `AXAuditNode_v1` 하나가 담긴 응답이 있다. (관찰) [C2]

| 필드 | 뜻 |
| --- | --- |
| `AuditElementValue_v1` | 요소인 `AXAuditElement_v1` |
| `HumanReadableDescriptionValue_v1` | 요소 설명 |
| `HumanReadableRoleDescriptionValue_v1` | 특성 또는 역할의 설명. 기기 언어를 따르는 것으로 추정 |
| `IsIgnoredValue_v1` | 접근성에서 제외됐는지 |

실기기에서 `_AXHierarchyElementsAttribute`를 묻자 같은 형식이 왔다. 하위 요소는 `ChildrenValue_v1`에 담겼고 위치 필드는 없었다. [D1] **전체 화면을 한 번에 읽는 방법으로 확인된 것은 아니다.**

C1의 기능 목록에는 있지만 뜻과 인자를 모르는 메서드도 있다. 이름만 보고 호출하지 않는다.

- `deviceElement:valueForParameterizedAttribute:withObject:`
- `deviceFetchSpecialElement:`
- `deviceInspectorEnable:`
- `deviceInspectorLockOnCurrentElement`
- `deviceInspectorInformCurrentCursorPosition:`
- `deviceCurrentState`
- `deviceRunningApplications`
- `devicePerformFinalCleanup`

### 5.6 위치

- go-ios는 iPhone 13, iOS 18.4.1에서 `AXFrame`, `AXBounds`, `AXPosition`, `AXSize`를 속성 이름으로 조회했으나 값을 받지 못했다고 적었다. (보고) [G2]
- 좌표로 요소를 찾는 `deviceFetchElementAtNormalizedDeviceCoordinate:`는 실기기에서 빈 응답이 왔다. 서비스가 알리는 `deviceFetchResolvesElementsOnSimulator`를 근거로, go-ios는 시뮬레이터 전용이라고 판단했다. (보고) [G2]
- 앞의 속성 네 개와 `Frame`은 우리 실기기에서도 값을 주지 않았다. [D1] 좌표로 찾는 메서드는 시험하지 않았다.

### 5.7 감사 결과에 든 위치

감사는 화면 하나를 검사해 접근성 문제를 찾는 기능이다. (문서) [A1] 결과에 요소의 사각형이 들어 있다.

| 단계 | API 버전 21 이상 | API 버전 20 이하 |
| --- | --- | --- |
| 감사 종류 받기. 반환값은 목록 | `deviceAllSupportedAuditTypes` | `deviceAllAuditCaseIDs` |
| 감사 시작. 인자는 감사 종류 목록 | `deviceBeginAuditTypes:` | `deviceBeginAuditCaseIDs:` |
| 완료 알림 | `hostDeviceDidCompleteAuditCategoriesWithAuditIssues:` | 같음 |

(보고) [G2] go-ios는 버전 21 이상의 감사 종류가 정수라고 설명하지만, 같은 라이브러리의 초기화 코드는 이 목록이 문자열이라고 전제한다. [G1] [G2] 항목의 형식은 미확인이다. 받은 목록을 해석하지 않고 그대로 돌려보낸다. 버전 20의 기록에서는 감사 종류 목록과 시작 인자를 모두 포장하지 않았다. (관찰) [C1] 21 이상은 미확인이다.

완료 알림에는 `AXAuditIssue_v1` 목록이 온다. C3의 목록은 `passthrough`로 포장돼 있고 항목도 각각 포장돼 있다. 위치 읽기와 관련된 필드는 다음과 같다. (관찰, 보고) [C1] [C3] [G2]

| 필드 | 뜻 |
| --- | --- |
| `AuditElementValue_v1` | 문제가 발견된 `AXAuditElement_v1` |
| `ElementRectValue_v1` | 사각형. `NSValue` 객체이며 `NS.special`은 3, `NS.rectval`은 `{{x, y}, {너비, 높이}}` 형식의 문자열 |
| `IssueClassificationValue_v1` | 문제 종류를 나타내는 정수 |
| `auditTestTypeValue_v1` | 문제 종류 이름. iOS 15 이상에서 온다고 보고됐다. |

사각형 단위는 포인트로 추정한다. 가로 화면일 때의 기준점은 모른다.

감사로 전체 요소의 위치를 대신할 수 없다. 문제가 없는 요소는 나오지 않고, 요소가 없는 것과 문제가 없는 것을 구분할 수도 없다. 감사 중 화면이 바뀌는지도 모른다.

## 6. 기기가 먼저 보내는 알림

알림은 요청과 무관하게 언제든 온다. 읽는 쪽이 특정 알림을 기다리느라 멈추면 다른 응답까지 막히므로, 모르는 알림도 계속 받아 처리해야 한다. (보고) [G7]

| 메서드 | 인자 | 뜻 |
| --- | --- | --- |
| `hostInspectorCurrentElementChanged:` | `AXAuditInspectorFocus_v1`, 포장 | 현재 요소가 바뀜. 초점을 비워도 온다. |
| `hostInspectorMonitoredEventTypeChanged:` | 정수, 그대로 | 감시 종류가 바뀜. iOS 27에서는 자동화 도구로 터치할 때도 온다고 보고됐다. [G7] |
| `hostInspectorNotificationReceived:` | 문자열, 포장 | 앱의 접근성 변경 알림. C1에는 `UIAccessibilityLayoutChangedNotification`이 있다. |
| `hostAppStateChanged:` | 사전, 그대로 | 앱 상태 변화. `state`, `state_description`, `displayID`, `execName`, `pid` 등을 담는다. |

위 네 알림은 모두 C1에서 관찰했다. 현재 요소 알림에는 어떤 이동 요청의 결과인지 알려 주는 번호가 없다. 이동 요청은 한 번에 하나만 보내고, 결과를 받거나 시간이 초과된 뒤 다음 요청을 보내야 짝을 맞추기 쉽다. 사용자가 화면을 만지거나 앱이 바뀌어 온 알림과 구분하는 방법은 모른다.

## 7. 오류와 비정상 상황

접근성 서비스가 실제로 보낸 오류 본문은 허용된 기록에 없다. 오류 코드나 문구를 가정하지 않는다.

| 상황 | 나타나는 모습 | 확실한 정도 |
| --- | --- | --- |
| 서비스 시작 실패 | lockdown 응답의 `Error` 문자열 | 보고 [G3] |
| 개발자 모드가 꺼짐 | RSD 목록에 서비스가 있고 `RSDCheckin`도 되지만, DTX 인사 중에 연결이 닫힘 | 관찰 [D2]. 원인은 추정 |
| RSD 목록에 서비스 없음 | 포트를 찾을 수 없음. 이미지 때문인지는 이것만으로 알 수 없다. | 보고 [G3] |
| 메서드 호출 오류 | DTX 종류 `0x4` | 보고 [G5] |
| 속성에 값 없음 | DTX 종류 `0x0`이고 본문 없음 | 관찰 [C1] |
| 초점 없음 | 현재 요소 알림에 `ElementValue_v1` 없음 | 관찰 [C1] |
| 응답이나 알림이 오지 않음 | 시간 초과. 순회의 끝, 화면 잠금, 연결 끊김 중 무엇인지 구분되지 않는다. | 모름 |
| DTX 시작 표시가 다름 | 메시지 경계를 잃은 상태. TLS 처리 방식이 맞지 않는 경우도 의심한다. | 앞부분은 보고 [G5], 뒷부분은 추정 |
| 화면이 바뀌어 요소가 사라짐 | 오래된 요소를 조회했을 때의 응답 | 모름 |
| 기기가 잠김 | 서비스 시작과 읽기의 동작 | 모름 |

응답 제한 시간은 규격에서 찾지 못했다. go-ios가 쓰는 기본값 5초는 라이브러리의 선택이다. [G5]

## 8. 실기기에서 확인할 시험

읽기만 하는 시험이다. 개인정보가 없는 설정 화면과, 스위치·입력칸·버튼을 하나씩 둔 시험 화면을 쓴다. 기기 식별자와 화면의 개인정보는 결과에 남기지 않는다. 각 시험에 iOS 버전, 연결 방식, 이미지 유무를 함께 적는다.

| 번호 | 시험 | 확인할 결과 |
| --- | --- | --- |
| 1 | 재부팅해 이미지가 내려간 상태에서 서비스 시작. 이어서 이미지를 올리고 반복 | 이미지가 필요한지. 개발자 모드를 켠 상태에서 확인한다. 끈 상태에서는 이미지가 있어도 막혔다. [D2] |
| 2 | lockdown 경로와 RSD 경로를 각각 시도하고 `deviceApiVersion` 호출 | iOS 27에서 되는 경로, 핸드셰이크 뒤 TLS 사용 여부 |
| 3 | `deviceCapabilities`, `deviceApiVersion`, `deviceInspectorCanNavWhileMonitoringEvents` 호출 | 버전과 감시 중 순회 가능 여부. 메서드 45개가 있고 읽기에 필요한 것이 모두 있음은 확인했다. [D1] |
| 4 | 표시를 끄고 감시 종류를 0으로 둔 뒤 `처음`, `다음` 이동 | 완료. 알림이 오고, 강조도 보였다. 이동 없이 읽을 때와 끝난 뒤에도 보이는지는 남았다. [D1] |
| 5 | 4번이 안 되면 표시와 감시를 하나씩 켜서 반복 | 순회에 필요한 최소 상태 |
| 6 | 마지막 요소에서 `다음`을 두 번 이동 | 끝을 알아내는 방법. 무응답, 반복, 처음으로 이동 중 어느 것인지 |
| 7 | 긴 목록 화면을 끝까지 순회 | 화면 밖 요소가 나오는지, 앱이 스크롤되는지, 요소당 걸리는 시간 |
| 8 | 현재 요소에 `_AXHierarchyElementsAttribute` 조회 | 여러 요소가 한 번에 오는지, 하위 요소·종류·위치 필드가 있는지 |
| 9 | 켜진 스위치와 꺼진 스위치의 `Value`, `TraitsHumanReadable` 비교 | 켜짐·꺼짐을 구분할 수 있는지 |
| 10 | 빈 입력칸, 글자가 든 입력칸, 비밀번호칸, 일반 글자 비교 | 입력칸을 구분할 수 있는지. `ElementClassName`이 값을 주는지 |
| 11 | 기기 언어를 바꿔 같은 요소 조회 | 특성 문자열이 언어를 따르는지 |
| 12 | 알림에 온 구역과 속성 이름을 모두 기록하고, `AXFrame` 등 5.6절의 속성 조회 | iOS 27에 위치나 원래 특성 값을 주는 속성이 있는지 |
| 13 | 감사를 한 번 실행 | 감사 종류의 형식, 사각형 단위, 감사 중 화면 변화 |
| 14 | 읽기를 마치고 감시 종류 0, 표시 끔, 앱 감시 끔, 초점 비움을 보낸 뒤 터치 | 강조가 사라지고 앱이 터치를 받는지 |
| 15 | 압축 기능을 알리지 않고 연결 | 연결이 유지되는지, `0x0707` 메시지가 오지 않는지 |

### 9절의 서비스에 남은 시험

| 확인할 것 | 통과 기준 |
| --- | --- |
| 위치 | 받은 위치를 누르면 그 버튼이 눌림 |
| 켜진 스위치 | 값이 꺼진 스위치의 `0`과 다름 |
| 일반 입력칸 | 버튼이나 글자와 구분됨 |
| 요소 누르기 | 화면이 바뀜. 포커스를 옮기든 안 옮기든 설정의 `일반` 줄에서는 바뀌지 않았다. [D4] |
| 화면 표시 | 읽은 뒤에도 초록 테두리가 없음 |

## 9. 화면 전체를 한 번에 보내는 서비스

`com.apple.accessibility.axAuditDaemon.remoteAXService`는 앞에 열린 화면의 요소를 한 덩어리로 보낸다. 요소를 하나씩 옮길 필요가 없고 위치도 함께 온다. [D3]

[D3]이 붙은 내용은 우리 실기기에서 확인했다. 나머지는 공개 글의 보고다. 비슷한 도구의 README, 이슈, PR 설명 글만 읽었고 소스는 보지 않았다.

### 9.1 연결 순서

| 순서 | 할 일 | 확실한 정도 |
| --- | --- | --- |
| 1 | 신뢰된 터널을 열고 RSD 목록에서 이 서비스의 포트를 찾는다. 이름에 `.shim.remote`가 없다. | 관찰 [D3] |
| 2 | 포트에 연결한다. `RSDCheckin`과 lockdown 없이 바로 4절의 DTX 메시지를 쓴다. | 관찰 [D3] |
| 3 | `_notifyOfPublishedCapabilities:`로 `com.apple.private.DTXConnection` 1을 알린다. 압축은 알리지 않았다. | 관찰 [D3] |
| 4 | `clientNeedsAccessibility:`에 참을 넣어 0번 채널로 보낸다. 응답은 요구하지 않는다. | 관찰 [D3] |
| 5 | 기기가 보내는 `processDataFromRemoteDevice:`를 받는다. | 관찰 [D3] |
| 6 | `clientNeedsAccessibility:`에 거짓을 넣어 보내고 답이나 연결 종료를 기다린다(9.4절). | 관찰 [D3] |

기기는 연결마다 인자 없는 `hostAPIVersion`도 한 번 보냈다. DTX 확인 응답 말고는 답하지 않아도 읽혔다. [D3]

연결 직후의 인사는 설명이 엇갈린다.

| 출처 | 설명 |
| --- | --- |
| agent-iphone [M1] | 지원 기능을 알리는 DTX 인사를 하면 멈추므로 건너뛴다. |
| quern [Q1] | 인사를 하는 일반 DTX 라이브러리로 연결해 읽었다. |
| iphone-control [R1] | 연결할 때 `deviceAPIVersion`을 묻는다. |
| turnover [T1] | 연결할 때 API 버전을 주고받았고 26이었다. 두 접근성 서비스 중 어느 쪽인지는 적지 않았다. |

**우리 기기에서는 3번을 보내야 했던 것으로 보인다.** 3번 없이 한 번 시도했을 때는 8초 동안 자료가 오지 않았다. 3번을 보낸 뒤에는 모두 읽혔다. [D3] 재부팅 직후의 첫 시도라서 실패했을 가능성은 남아 있다.

### 9.2 메시지

| 방향 | 메서드 | 내용 |
| --- | --- | --- |
| 호스트 → 기기 | `clientNeedsAccessibility:` | 참이면 화면 자료를 보내기 시작하고, 거짓이면 멈춘다. |
| 기기 → 호스트 | `processDataFromRemoteDevice:` | 바이트열 하나. 풀면 보관 객체 안에 보관 객체가 한 겹 더 있다. |
| 호스트 → 기기 | `processDataFromHost:` | 요소나 속성을 따로 묻는 요청. 요청의 바이트 형식은 글에 없다. |

(보고) [Q1]

화면 자료는 두 번 온다. 첫 자료에는 식별자가 없고, 뒤이은 추가 자료에 식별자가 들어 있다. (관찰) [D3] 간격은 실기기에서 0.3~1.5초였다. 화면이 바뀌고 있다는 알림도 같은 메서드로 온다. (보고) [Q1]

홈 화면 자료는 약 500KB이며 대부분 아이콘 그림이다. (보고) [Q1] 큰 메시지와 조각난 메시지를 받을 수 있어야 한다.

### 9.3 응답 필드

자료의 `treeDump`는 요소를 나란히 늘어놓은 `AXPTranslatorResponse` 목록이다. 요소마다 **속성 번호를 키로 쓰는 사전**이 있다. 계산기에서는 170개 항목 가운데 24개에 이 사전이 있었다. 나머지는 건너뛴다. [D3]

번호의 뜻은 다음과 같다. (보고) [Q1] 실기기에서도 3, 21, 25, 53, 77번이 이 뜻과 맞았다. [D3]

| 번호 | 뜻 | 비고 |
| --- | --- | --- |
| 3, 33 | 이름 | 일반 문자열이거나 꾸밈이 있는 문자열 |
| 53, 64 | 값 | 비행기 모드가 꺼져 있으면 `0` |
| 77 | 특성 | 비트를 합친 정수 |
| 21, 43, 48 | 위치 | `NSValue` 객체. `NS.rectval`에 `{{x, y}, {너비, 높이}}` 문자열이 있음 [D3] |
| 1, 112 | 누를 지점 | |
| 25 | 식별자 | 추가 자료에만 있음 |
| 8, 9 | 하위 요소 | 빠진 것이 있어 전체 목록을 대신하지 못함 |
| 13 | 앱이 정한 동작 | |
| 62 | 그림 | 버려도 됨 |
| 60 | 요소 번호 | `ElementData`가 20바이트. 3절 서비스에서 같은 요소를 가리킴. 한 요소로 확인 [D4] |

quern은 이름, 식별자, 위치, 값, 종류를 WebDriverAgent의 결과와 견줘 확인했다고 적었다. [Q1] iphone-cli는 다른 iOS 버전에서 번호가 달라질 수 있다고 경고한다. [H1]

**특성 비트**로 종류를 구분한다. 언어와 무관하다.

| 비트 값 | 뜻 | 확실한 정도 |
| --- | --- | --- |
| 1 / 2 / 64 / 65536 | 버튼 / 링크 / 글자 / 제목 | 보고 [Q1] |
| 256 | 사용할 수 없음 | 보고 [Q1] |
| 1024 | 검색칸. 이름은 비어 있고 값에 안내 문구가 왔다. | 관찰 [D3] |
| 2의 53제곱 | 스위치 | 비행기 모드에만 있었음. 관찰 [D3]. Apple 문서에 없는 비트다. |
| 32 | 키보드 키. 계산기의 숫자와 연산자 | 관찰 [D3] |
| 2의 33제곱 | 앱 자체를 뺀 모든 요소에 있음. 뜻은 모름 | 관찰 [D3] |

검색칸이 아닌 일반 입력칸을 나타내는 비트는 찾지 못했다.

**위치 단위는 포인트다.** 설정 화면에서 WebDriverAgent와 1포인트 안에서 맞았다. (보고) [Q1] 가로 화면의 기준점은 모른다. 홈 화면 위젯 안의 요소는 화면이 아니라 위젯을 기준으로 올 수 있다. (보고) [S1]

화면에 보이고 VoiceOver가 닿는 요소만 나온다. (보고) [Q1]

### 9.4 끝낼 때 지킬 것

**거짓을 보내지 않고 연결을 끊으면 아이폰이 느려진다.** 기기가 약 0.9초마다 화면을 계속 다시 읽고, 홈 화면 프로세스의 CPU 사용률이 90~100%까지 올랐다. 나중에 연결한 다른 프로그램은 이 상태를 풀지 못한다. (보고) [P1]

1. 성공, 실패, 시간 초과, 중단 가운데 무엇으로 끝나도 거짓을 보낸다.
2. 응답 필요로 보내고, 답이 오거나 기기가 연결을 닫을 때까지 기다린다. 보통 1밀리초 안에 답이 오며 pinky는 1초까지 기다린다.
3. 그다음 연결을 닫는다. 터널은 계속 써도 된다.

거짓을 보내면 기기가 서비스 연결을 닫는다. 같은 서비스 연결로 다시 읽을 수 없으므로, 같은 터널에서 서비스 포트에 새로 연결한다. 이렇게 여섯 번 이어 읽었다. (관찰) [D3]

### 9.5 오류와 한계

| 상황 | 나타나는 모습 | 확실한 정도 |
| --- | --- | --- |
| 개발자 모드가 꺼짐 | RSD 목록에서 서비스가 사라짐. 이미지가 올라와 있어도 같다. | 관찰 [D2] |
| 앞에 열린 앱이 바쁨 | 읽기가 멈추고, 새 연결의 첫 요청도 함께 막힘 | 보고 [R1] |
| `더 보기` 목록으로 들어간 탭을 읽음 | **그 앱이 종료될 수 있음.** iOS 27.0.1과 27.2.1에서 UIKit 앱에 나타났다. 설정, Safari, 홈 화면은 괜찮았다. | 보고 [Q2] |
| 큰 웹 화면 | 요소 하나에 2~3.5초 걸릴 수 있음 | 보고 [P2] |
| 한 터널에서 RSD 연결을 두 번째로 맺음 | 인사는 되지만 서비스 연결이 거절됨. 첫 RSD 연결 안에서는 여러 번 읽을 수 있음. iOS 27.2.1에서 나타났다. | 보고 [Q1] |
| 기기의 접근성 상태가 꼬임 | 앱 요소 하나만 오고 내용이 비어 있음. iOS 27.0.1에서 한 번 나타났다. | 보고 [Q1] |

다른 도구의 속도와 화면 표시는 다음과 같이 보고됐다. 측정한 기기와 화면이 서로 달라 직접 비교할 수 없다.

| 출처 | 한 화면을 읽는 시간 | 아이폰의 표시 |
| --- | --- | --- |
| quern [Q1] | 1.9~3.0초 | 언급 없음 |
| agent-iphone [M1] | 약 1.2초 | 언급 없음 |
| poki [K1] | 1.2초. 이 가운데 0.9초는 자료를 받기 시작할 때까지의 시간 | 요소 182개를 읽는 동안 없었음 |

### 9.6 개발자 모드 없이 읽는 공식 방법

**찾지 못했다.** 없다고 증명한 것은 아니다. 우회 취약점과 탈옥은 조사하지 않았다.

| 후보 | 결과 | 확실한 정도 |
| --- | --- | --- |
| 이 서비스 | 개발자 모드를 끄면 목록에서 사라짐 | 관찰 [D2] |
| 3절의 검사 서비스 | 목록에는 남지만 DTX 인사 중에 닫힘 | 관찰 [D2] |
| 맥의 iPhone 미러링 창을 맥 접근성 기능으로 읽기 | macOS 27.2에서 아이폰 화면 자리가 비어 있었음 | 보고 [T1] |
| Xcode의 UI 시험 기능으로 읽기 | Xcode에서 아이폰에 앱을 실행하려면 개발자 모드가 필요함. 시험용 앱도 같다고 봄 | 앞부분은 문서 [A5], 뒷부분은 추정 |
