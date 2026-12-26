[English](README.md)

<p align="center">
  <img src="assets/logo.png" alt="orchardhand 로고" width="180">
</p>

<h1 align="center">orchardhand</h1>

<p align="center">AI 에이전트에게 실제 아이폰을 맡겨 보세요.</p>

orchardhand는 AI 에이전트가 실제 아이폰의 화면을 보고, 누르고, 글자를 입력하게 해 주는 도구예요. 컴퓨터에서 `ohand`
명령으로 iOS 27 아이폰을 조작하고, 연결은 기기끼리 잇는 사설 네트워크인 [Tailscale](https://tailscale.com)로 해요.
아이폰에는 Tailscale 앱만 있으면 되고, 전용 앱은 필요 없어요. Mac이나 유료 Apple 개발자 계정이 없어도 괜찮아요.
iPhone 18 시리즈는 아직 지원하지 않아요.

```sh
ohand open com.apple.calculator
ohand screen --image now.png
ohand tap 0.5 0.25               # 화면 왼쪽 위에서부터 잰 비율
```

> **아직 초기 실험 단계예요.** 지금까지 Mac에서 아이폰 두 대(iOS 27.2.1)로만 확인했어요. Windows와 Linux에서는 빌드와
> 테스트만 통과했고, 실제 아이폰을 조작해 보지는 않았어요.

- 클라우드 컴퓨터에서 에이전트를 실행한다면 [클라우드 에이전트 안내](docs/guides/cloud-agent.md)를 따라 하세요.
- VoiceOver를 사용한다면 [화면을 보지 않고 설정하기](docs/start/without-looking.md)를 읽어 보세요. `ohand setup`은 소리로 듣기 좋게
  만들었지만, 스크린 리더로는 아직 확인하지 않았어요.

## 지금 되는 것

실제 아이폰에서 확인한 것

- 화면 캡처, 누르기, 앱 열기, 화면 잠그기
- 키보드처럼 키를 눌러 한국어와 영어 입력하기
- 아이폰을 재시동하면 사라지는 Apple 개발자 이미지(조작에 필요한 파일) 다시 넣기(한 번만 확인)
- 연결을 계속 열어 두고 조작하는 [Rust 모듈](docs/guides/open-connection.md)(일부 기능만 확인)

모의 아이폰(컴퓨터에서 흉내 낸 아이폰)에서만 확인한 것

- 에이전트를 하나씩 초대하거나 승인하는 [MCP 서버](docs/access.md). 조작 권한은 언제든 되찾을 수 있어요. 실제 아이폰에서는
  에이전트 하나가 HTTPS 없이 계산기를 한 번 사용해 봤어요.
- 아이폰을 조작할 수 없을 때 [원인과 할 일](docs/reference/status.md#causes) 알려 주기(조작할 수 있는지 확인하는 기능은 실제
  아이폰에서도 확인)
- 화면의 글자와 버튼을 [텍스트로 읽기](docs/cli.md#read-the-screen). 직접 서명해 설치하는 [러너 앱](docs/guides/runner.md)으로도
  읽을 수 있는데, 이 앱도 실제 아이폰에서는 아직 확인하지 않았어요.
- [단축어로 에이전트를 멈추고 아이폰을 되찾은 뒤 답 듣기](docs/guides/ask-by-voice.ko.md#아이폰을-되찾는-단축어)
- 사람이 조작 권한을 가져가거나 돌려줄 때 [알아차리고, 정해 둔 프로그램 실행하기](docs/reference/events.md#wait-and-hooks)
- 정해 둔 작업을 [일정한 간격에 한 번만](docs/cli.md#routines-that-run-by-the-clock) 실행하기
- Safari 탭이 주고받는 [네트워크 요청 보기](docs/network.md)

눌러도 가끔 반응이 없으니, 누를 때마다 화면을 확인하세요. 첫 `ohand` 명령은 아이폰을 Wi-Fi에 연결하고 실행하세요. 셀룰러
데이터에서는 iOS가 새 연결을 거부하거든요. 다음 명령부터는 처음 연 연결을 이어서 사용하고, 30분 동안 명령이 없으면 연결을 닫아요.

## 설치

아직 내려받을 파일이 없어서 직접 빌드해야 해요. [Rust](https://rustup.rs) 1.89 이상을 준비하고 실행하세요.

```sh
git clone https://github.com/oobg/orchardhand
cd orchardhand
scripts/install.sh
```

Windows에서는 마지막 줄 대신 이 명령을 실행하세요. 이 스크립트만 실행하도록 허용하고, 설정은 바꾸지 않아요.

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

빌드하려면 Perl과 C 컴파일러도 필요해요. [시스템별로 설치할 것](docs/start/install.md#what-you-need)을 확인하세요. 케이블을
사용할 때는 Windows에 Apple Devices 앱을, Linux에 `usbmuxd`를 설치하세요.

에이전트가 설치할 때는 `scripts/install.sh --no-setup`을 사용하세요. 이 옵션이 없으면 사람이 할 일을 기다리느라
명령이 끝나지 않을 수 있어요. [설치 자세히 보기](docs/start/install.md)

## 첫 단계

컴퓨터와 아이폰에 [Tailscale](https://tailscale.com)을 설치하고, 페어링할 때는 둘을 같은 Wi-Fi에 연결하세요. 설치가
끝나면 설정이 바로 시작돼요. 나중에 다시 시작하려면 이 명령을 실행하세요.

```sh
ohand setup
```

아이폰을 연결하고 에이전트를 초대하는 일까지 도와줘요. 컴퓨터 언어가 한국어면 할 일을 한국어로 하나씩 알려 주고, 그
일을 마치면 저절로 다음으로 넘어가요. **[처음 시작하기](docs/start/first-start.md)에 모든 단계가 한 장으로 있어요.**

이 설정은 아직 모의 아이폰으로만 테스트했어요.

아이폰 없이 서버만 시험하려면 Tailscale을 켜고 `ohand serve --fake`를 실행하세요. 그다음 `ohand invite`를 실행하고,
[복사한 초대 글을 에이전트에게 붙여 넣으세요](docs/access.md#invite-an-agent).

## 안전

- `ohand`와 MCP 서버는 [보호 목록](docs/access.md#protected-apps)에 있는 앱을 조작하지 않습니다. 처음부터 여러 은행 앱과 결제
  앱이 들어 있습니다. 러너로 조작할 때는 이 목록이 적용되지 않습니다. 초대나 승인 절차는
  MCP 서버에만 있습니다. `ohand` 명령은 승인 없이 실행되지만, 보호 목록과 조작 권한은 똑같이 확인합니다.
- 에이전트는 `ohand serve`를 실행하는 곳과 다른 컴퓨터나 다른 사용자 계정에서 실행해야 합니다. 그러지 않으면 에이전트가
  스스로를 초대할 수 있습니다.
- 페어링 파일이 있으면 누구나 아이폰을 조작할 수 있습니다. 비밀번호처럼 보관해야 합니다.
- 러너에는 로그인 절차가 없어서 주소에 접속할 수 있으면 누구나 아이폰을 조작할 수 있습니다. 직접 관리하지 않는
  네트워크에는 절대 공개하면 안 됩니다.
- 화면에 에이전트를 속이는 지시가 적혀 있을 수 있습니다. 메시지 전송, 결제, 계정 변경은 사람이 직접 확인해야 합니다.

에이전트에게 맡기기 전에 [안전 문서](docs/safety.md)를 읽으세요.

## 문서

[전체 문서 목록](docs/README.md)에 시작하기부터 기여 방법까지 순서대로 있어요. 아직 영어로만 볼 수 있어요.

## 이름

orchard(과수원)와 farmhand(농장 일꾼)를 합친 말로, 과수원 일을 대신해 주는 손이라는 뜻이에요.

## 라이선스

[MIT](LICENSE). [idevice](https://github.com/jkcoxson/idevice)와
[WebDriverAgent](https://github.com/appium/WebDriverAgent)를 사용해요. [사용한 프로젝트의 라이선스](LICENSES)
