<p align="center">
  <img src="assets/logo.png" alt="orchardhand 로고" width="160">
</p>

<h1 align="center">orchardhand</h1>

<p align="center">Tailscale로 아이폰을 연결해 터미널이나 AI 에이전트로 조작하세요.</p>

<p align="center"><a href="README.md">English</a></p>

## 주요 기능

- 앱을 열고 화면을 텍스트로 읽거나 이미지로 저장해요.
- 이름이나 위치로 버튼을 누르거나 화면을 쓸어 넘길 수 있어요. 한국어와 영어 입력도 지원해요.
- MCP 서버로 에이전트를 초대하고 보호할 앱을 정해요. `ohand take`로 언제든 아이폰을 되찾을 수 있어요.

## 빠른 시작

iOS 27 이상을 설치한 아이폰과 호스트로 쓸 컴퓨터(macOS, Windows, Linux)가 필요해요. iPhone 18 시리즈는 아직 지원하지 않아요.
두 기기에서 [Tailscale](https://tailscale.com)을 켜고 페어링할 때는 같은 Wi-Fi에 연결하세요.
무료 Apple ID로 충분하고 아이폰에 orchardhand 전용 앱을 설치할 필요는 없어요.

정식 버전이 나오면 [빌드 없이 설치](docs/start/install.md#install-without-building)할 수 있어요.
소스 코드로 설치하려면 Rust 1.89 이상, Perl, C 컴파일러 등 [운영체제별 빌드 도구](docs/start/install.md#what-you-need)를 준비하세요.

```sh
git clone https://github.com/oobg/orchardhand
cd orchardhand
```

**macOS와 Linux**

```sh
scripts/install.sh
```

**Windows(PowerShell)**

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

설치가 끝나면 [설정 안내](docs/start/first-start.md)에 따라 개발자 모드를 켜고 아이폰을 페어링하세요.
중간에 멈췄다면 `ohand setup`으로 이어서 진행하세요. 에이전트가 아이폰을 쓰는 동안에는 컴퓨터를 켜 두세요.

## 자주 쓰는 명령어

직접 명령어만 쓰려면 에이전트 초대 단계에서 Ctrl+C를 누르세요. 계산기에 0이 표시된 상태에서 아래 예시를 따라 해 보세요.

```sh
ohand status                       # 연결 확인
ohand open com.apple.calculator    # 계산기 열기
ohand screen                       # 화면 읽기
ohand tap --name 7                 # 숫자 7 누르기
ohand screen --image result.png    # 결과를 이미지로 저장
```

## AI 에이전트를 위한 가이드

- 사용자에게 호스트에서 [`ohand invite`](docs/access.md#invite-an-agent)를 실행해 달라고 요청하세요.
  받은 일회용 초대로 [MCP 서버](docs/serve.md)에 연결하세요.
- MCP에서는 `iphone_read_screen`으로, [CLI](docs/reference/commands.md)에서는 `ohand screen --json`으로 화면을 읽으세요.
  한 번 조작할 때마다 화면을 다시 읽어 결과를 확인하세요.
- [보호 앱](docs/access.md#protected-apps)은 사용자에게 맡기세요. 사용자가 `ohand take`로 아이폰을 되찾으면
  조작을 멈추고 사용자가 `ohand give`를 실행할 때까지 기다리세요.

## 문서

[전체 문서](docs/README.md) · [첫 명령어](docs/start/first-commands.md) · [에이전트 관리](docs/access.md) ·
[안전 안내](docs/safety.md) · [VoiceOver 설정](docs/start/without-looking.md) · [말로 부탁하기](docs/guides/ask-by-voice.ko.md)

## 라이선스

[MIT](LICENSE) · [외부 구성 요소 라이선스](LICENSES)
