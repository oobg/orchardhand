# 개발자 이미지 없이 누르기: 후보 조사

**네트워크 연결만으로 이미지 없이 모든 앱을 누르는 방법은 찾지 못했다.** 앞서 시도한 요소 누르기는 직접 개발하는 앱에서만 되는 기능으로 보인다. 이미지 없이 여러 앱을 누를 수 있는 길은 iPhone 미러링과 실제 블루투스 입력 장치다. 둘 다 아이폰 가까이에 맥이나 장치가 있어야 한다.

조사는 2026-12-24에 했다. 개발자 모드는 켜져 있다고 본다. **아래 후보는 모두 실기기에서 시험하지 않았다.** 취약점, 탈옥, 서명이나 권한 우회는 찾지 않았다.

## 1. 요소 누르기가 안 된 이유

**가장 그럴듯한 이유는 앱이 우리가 개발한 것이 아니어서다.**

- Apple 개발자 포럼에 같은 증상이 있다. Accessibility Inspector의 동작 실행 버튼이 캘린더 앱에서 듣지 않는다는 질문이다. 답변은 요소의 계층과 동작 실행은 직접 개발하는 앱에서만 되며, 의도된 것이라고 설명한다. [F1]
- 우리가 누른 계산기와 설정도 직접 개발한 앱이 아니다. 이미지가 있든 없든 결과가 같았던 것과도 맞는다.
- 기기 기록의 `allowDeveloperAttributes: NO`가 이 제한을 가리키는 것으로 **추정한다.** 무엇이 이 값을 켜는지 적은 공개 문서는 찾지 못했다. 앱이 개발용으로 서명됐는지로 정해질 가능성이 있지만 확인하지 않았다.

F1은 사람인지 확인하는 화면 때문에 원문을 열지 못했다. 검색 결과에 나온 내용으로만 읽었다.

이 제한을 푸는 방법은 찾지 않는다. **같은 서비스의 다른 동작도 같은 제한을 받을 가능성이 높다.**

| 동작이나 요청 | 아는 것 |
| --- | --- |
| `AXAction-2010` | 활성화. go-ios가 이 이름을 붙였다. |
| `AXAction-2006`, `AXAction-2007` | **뜻을 모른다.** 공개 문서에 없다. 설정의 `일반` 줄에는 있었고 계산기의 `5`에는 없었다. 스크롤과 관련됐을 수 있지만 추정이다. |
| `deviceElement:setValue:attribute:` | 이름으로 보아 요소의 값을 바꾼다. 누르기는 아니다. |
| `deviceUpdateAccessibilitySetting:withValue:` | 접근성 설정을 바꾼다. 허용된 통신 기록에 있는 이름은 색상 반전, 대비 증가, 투명도 줄이기, 동작 줄이기, 글자 크기다. 전체 키보드 접근이나 음성 명령은 없었다. |

## 2. 이미지 없을 때의 서비스

**HID와 화면 서비스는 이미지에서 오는 것으로 추정한다.** 이미지가 없을 때의 서비스 이름은 저장하지 않아 아직 확정할 수 없다.

| 상태 | 서비스 수 | HID |
| --- | --- | --- |
| 개발자 모드 켬, 이미지 있음 | 85 | 있음 |
| 개발자 모드 켬, 이미지 없음 | 64 | **이름을 저장하지 않음** |
| 개발자 모드 끔, 이미지 있음 | 83 | 있음 |

추정한 근거는 세 가지다.

1. idevice(MIT)의 코드 설명은 HID를 처리하는 `dtuhidd`가 이미지에 든 프로그램이라고 적었다.
2. 개발자 모드를 켠 상태에서 이미지 유무의 차이는 21개다. 맥의 Xcode에 든 이미지에서 원격 서비스 이름 12개를 찾았고, 모두 85개 목록에 있다. 85개 가운데 이 12개에 없는 `com.apple.coredevice.*`는 9개다. **더하면 21개로 차이와 맞는다.**
3. 9개는 `hid.indigo`, `hid.universalhid`, `hid.universalhidservice`, `displayservice`, `screencaptureservice`, `devicecontrol`, `configuration`, `locationservice`, `pasteboardservice`다.

맥에 있던 이미지는 빌드 `17F113`이고 HID 이름은 없었다. 아이폰에 올린 이미지와 판이 다를 수 있다. 이 이미지에서는 서비스 설정 파일의 이름만 읽었고 프로그램은 분석하지 않았다.

**Apple Device Hub가 이미지를 쓰는지는 Apple 문서에 없다.** 문서에는 실기기 화면을 보고 조작할 수 있다고 나온다. [H1] 개발자 모드를 끄면 원격으로 보거나 조작할 수 없다는 설명도 있다. [H2] 위 추정이 맞으면 Device Hub도 이미지의 서비스를 쓴다고 본다. 이미지 없는 상태에서 Device Hub로 화면을 열면 맥이 이미지를 자동으로 올릴 수 있으므로, 전후의 이미지 상태를 함께 봐야 한다.

## 3. 후보

가능성은 이미지 없이 다른 회사의 앱까지 누를 수 있는지를 기준으로 매겼다.

| 후보 | 근거 | 필요한 것 | 가능성 | 확인할 시험 |
| --- | --- | --- | --- | --- |
| iPhone 미러링 | 맥에서 누르기, 밀기, 입력을 하는 Apple 기능 [M1] | Apple Silicon이나 T2 맥, 같은 Apple 계정, 블루투스와 Wi-Fi, 잠긴 채 가까이 있는 아이폰. 유럽 연합에서는 안 됨 | **높음.** 멀리서는 안 됨 | 이미지 없이 계산기를 열고 맥에서 `5`를 누름 |
| 블루투스 키보드와 전체 키보드 접근 | Tab으로 옮기고 스페이스로 활성화 [K1] | 키보드로 동작하는 작은 보드, 아이폰 설정 변경과 짝짓기 | **높음.** 보드가 아이폰 가까이 있어야 함 | 실제 키보드로 계산기의 `5`까지 옮겨 누른 뒤 화면 전체 읽기로 확인 |
| 블루투스 마우스와 AssistiveTouch | 화면의 포인터를 움직여 누름 [P1] | 위와 같음 | **높음.** 좌표를 맞추는 일이 더 필요함 | 실제 마우스로 누름. 그다음 움직인 거리와 화면 거리를 잼 |
| 맥의 스위치 제어 | 맥에 연결된 스위치로 아이폰을 조작 [S1] | 같은 Wi-Fi와 Apple 계정, 맥에서 스위치 제어 켜기 | 중간. 훑는 방식이라 느리고, 프로그램으로 다룰 수 있는지 모름 | 맥에서 아이폰에 연결해 `5`를 고름 |
| 음성 명령 | 화면의 항목을 말로 누름. 한국어를 지원함 [V1] [V2] | 아이폰 설정 변경, 들리는 곳의 스피커 | 중간. 소음과 오인식이 있음 | "5 탭하기"를 맥 스피커로 재생함 |
| 단축어 자동화와 App Intents | 메시지나 이메일을 받으면 확인 없이 실행할 수 있음 [A1] | 단축어를 미리 만들어 둠, 앱이 동작을 제공해야 함 | **정해진 동작만 높음.** 임의의 버튼은 못 누름 | 메시지 하나로 앱을 여는 단축어를 실행함 |
| Safari WebDriver | 웹 화면에 한 손가락 터치를 넣음 [W1] | 원격 자동화 켜기, 맥. 문서에는 케이블이 필요하다고 나옴 | **자동화 창의 웹 화면만 높음** | 시험용 웹 페이지의 버튼을 누름 |
| 웹 검사기 | 연결한 맥에서 Safari와 검사를 허용한 웹 화면을 다룸. 처음 한 번 케이블을 쓰면 네트워크로도 됨 [W2] | 웹 검사기 켜기 | 웹 화면만 중간 | 시험용 페이지에서 버튼을 누르는 스크립트를 실행함 |
| 요소 누르기를 우리 앱에 사용 | 직접 개발하는 앱에서는 된다는 답변 [F1] | 우리가 서명한 앱을 설치함 | **우리 앱만 높음** | 시험용 앱에서 누르고 `allowDeveloperAttributes`를 봄 |
| FaceTime 원격 제어 | 상대의 화면을 누르고 밀 수 있음 [T1] | iOS 18 이상 기기 하나 더, 연락처 등록, 매번 허용 | 낮음. 사람이 허용해야 함 | 하지 않음 |
| 이미지 없이 HID 서비스 쓰기 | 2절의 추정이 틀렸을 때만 가능함 | 없음 | **낮음** | 이미지 없는 상태에서 서비스 이름 읽기 |
| XCTest나 WebDriverAgent | 앱을 조작하는 Apple 시험 기능 | 서명한 앱, `testmanagerd` | **낮음.** 이 서비스 이름이 이미지에 있음 | 하지 않음 |

목록에는 `com.apple.private.siriappintentsd.orchestrator`도 있었다. 이름으로 보아 App Intents와 관련되지만 공개 문서가 없어 후보에서 뺐다.

## 4. 권하는 순서

1. **이미지 없는 상태에서 서비스 이름을 한 번 읽는다.** 누르지 않으며 설정도 바꾸지 않는다. 다음에 아이폰을 재부팅할 일이 있을 때 이미지를 올리기 전에 하면 된다. 이 시험만을 위해 재부팅하지는 않는다.
2. **2006과 2007의 설명을 읽는다.** 기기가 동작마다 사람이 읽는 이름을 함께 주는지 본다. 포커스를 옮기므로 초록 테두리가 잠깐 보인다. 누르기는 보내지 않는다.
3. **실제 블루투스 키보드로 전체 키보드 접근을 써 본다.** 되면 작은 보드로 바꿀 가치가 있는지 정한다. 아이폰 설정을 바꿔야 하므로 오너의 동의가 필요하다.
4. 맥이 늘 아이폰 옆에 있다면 iPhone 미러링이 가장 간단하다.

**멀리서 모든 앱을 누르는 것이 목표라면 이미지를 유지하는 지금 방식이 가장 현실적이다.** 재부팅 뒤 이미지를 다시 올리는 일을 확실하게 만드는 편이 새 누르기 방법을 찾는 것보다 낫다.

## 5. 출처

| 표시 | 자료 |
| --- | --- |
| F1 | [Accessibility Inspector's actions not working on iOS devices](https://developer.apple.com/forums/thread/723880). 검색 결과로만 읽음 |
| H1 | [Interacting with your app in Device Hub](https://developer.apple.com/documentation/xcode/interacting-with-your-app-in-device-hub) |
| H2 | [Manage Device Hub access on your iPhone](https://support.apple.com/guide/personal-safety/ips37dbab2a1/web) |
| M1 | [iPhone Mirroring](https://support.apple.com/en-us/120421) |
| K1 | [Control iPhone with an external keyboard](https://support.apple.com/guide/iphone/ipha4375873f/ios) |
| P1 | [Use a pointer device with AssistiveTouch](https://support.apple.com/en-us/111775) |
| S1 | [Use Switch Control to control another Apple device](https://support.apple.com/en-us/118667) |
| V1 | [Use Voice Control to interact with iPhone](https://support.apple.com/guide/iphone/iph2c21a3c88/ios) |
| V2 | [iOS Feature Availability](https://www.apple.com/ios/feature-availability/) |
| A1 | [Add automations to Shortcuts](https://support.apple.com/guide/shortcuts/apdfbdbd7123/ios). 확인을 요구했다는 사용자 보고도 있다. |
| W1 | [WebDriver is Coming to Safari in iOS 13](https://webkit.org/blog/9395/webdriver-is-coming-to-safari-in-ios-13/). 2019년 글 |
| W2 | [Inspecting iOS and iPadOS](https://developer.apple.com/documentation/safari-developer-tools/inspecting-ios) |
| T1 | [Request or give remote control in a FaceTime call](https://support.apple.com/guide/iphone/iph5d70f34a3/ios) |

서비스 수와 기기 기록은 [화면 읽기 규격](screen-reading-protocol.md)의 시험에서 얻었다. 85개와 83개의 이름은 같은 날 저장한 시험 출력에서 확인했다.
