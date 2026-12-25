[English](README.md)

<p align="center">
  <img src="assets/logo.png" alt="orchardhand 로고" width="180">
</p>

<h1 align="center">orchardhand</h1>

<p align="center">AI 에이전트에게 실제 아이폰을 맡겨 보세요.</p>

orchardhand는 AI 에이전트가 실제 아이폰의 화면을 보고, 누르고, 글자를 입력하게 해 주는 도구예요. 컴퓨터에서 `ohand`
명령으로 iOS 27 아이폰을 조작하고, 연결은 기기끼리 잇는 사설 네트워크인 [Tailscale](https://tailscale.com)로 해요.
아이폰에는 Tailscale 앱만 있으면 되고, 전용 앱은 필요 없어요. Mac이나 유료 Apple 개발자 계정이 없어도 괜찮아요.

```sh
ohand open com.apple.calculator
ohand screen --image now.png
ohand tap 0.5 0.25               # 화면 왼쪽 위에서부터 잰 비율
```

> **아직 초기 실험 단계예요.** 지금까지 Mac에서 아이폰 두 대(iOS 27.2.1)로만 확인했어요. Windows와 Linux에서는 빌드와
> 테스트만 통과했고, 실제 아이폰을 조작해 보지는 않았어요.

- 클라우드 컴퓨터에서 도는 에이전트라면 [클라우드 에이전트 안내](docs/guides/cloud-agent.md)를 따라 하세요.
- VoiceOver를 쓴다면 [화면을 보지 않고 설정하기](docs/start/without-looking.md)를 읽어 보세요. `ohand setup`은 소리로 듣기 좋게
  만들었지만, 스크린 리더로는 아직 확인하지 않았어요.

## 지금 되는 것

실제 아이폰에서 확인한 것

- 화면 캡처, 누르기, 앱 열기, 화면 잠그기
- 키보드처럼 키를 눌러 한국어와 영어 입력하기
- 재시동하면 사라지는 Apple 개발자 이미지(조작에 필요한 파일) 되돌리기(한 번)
- [`ohand status`](docs/reference/status.md)로 조작할 수 있는 상태인지 확인하기
- 연결 하나를 계속 열어 두고, 앞에 있는 앱을 확인하며 한국어와 영어를 입력하는 [Rust 모듈](docs/guides/open-connection.md)(일부만)

모의 아이폰(컴퓨터에서 흉내 낸 아이폰)에서만 확인한 것

- 조작할 수 없을 때 [원인과 할 일](docs/reference/status.md#causes) 알려 주기
- 조작 권한이 바뀌기를 [기다리거나, 바뀔 때 프로그램 실행하기](docs/reference/events.md#wait-and-hooks)
- 루틴을 [정해 둔 간격으로만](docs/cli.md#routines-that-run-by-the-clock) 실행하기
- [Safari 탭이 보내는 것](docs/network.md) 목록 보기
- [아이폰 단축어](docs/access.md#from-the-iphone)로 조작 권한 가져오기
- [화면을 글자로 읽기](docs/cli.md#read-the-screen)
- 직접 서명해 설치하는 [러너 앱](docs/guides/runner.md)으로 화면 읽기(러너도 모의)
- 에이전트를 하나씩 초대하거나 승인하고, 조작 권한을 언제든 되찾는 [MCP 서버](docs/access.md)(실제 아이폰에서는 에이전트
  하나가 HTTPS 없이 계산기를 한 번 사용)

누르기가 가끔 빠지니, 누를 때마다 화면을 확인하세요. 첫 `ohand` 명령이 연결을 열고 다음 명령부터는 그 연결을 다시 써요.
iOS가 셀룰러 데이터에서는 새 연결을 거부하니, 첫 명령은 아이폰을 Wi-Fi에 연결하고 실행하세요.

## 설치

아직 내려받을 파일이 없어서 직접 빌드해야 해요. [Rust](https://rustup.rs) 1.89 이상을 준비하고 실행하세요.

```sh
git clone https://github.com/oobg/orchardhand
cd orchardhand
scripts/install.sh               # Windows: scripts\install.ps1
```

- **Windows:** 빌드에 [Strawberry Perl](https://strawberryperl.com), 케이블 연결에 Apple의 Apple Devices 앱이 필요해요.
- **Linux:** 빌드에 `perl`, 케이블 연결에 `usbmuxd`가 필요해요.

에이전트가 설치할 때는 `scripts/install.sh --no-setup`을 쓰세요. 이 옵션이 없으면 설정이 사람을 기다려서 명령이
끝나지 않을 수 있어요. [설치 자세히 보기](docs/start/install.md)

## 첫 단계

컴퓨터와 아이폰에 [Tailscale](https://tailscale.com)을 설치하고, 페어링할 때 한 번은 둘을 같은 Wi-Fi에 연결하세요. 설치가
끝나면 설정이 바로 시작돼요. 나중에 직접 시작하려면 이렇게 하세요.

```sh
ohand setup
```

컴퓨터 언어가 한국어면 한국어로 안내해요. 설정은 이 순서로 진행해요.

1. 아이폰을 페어링(이 컴퓨터를 아이폰에 등록)하고 Tailscale에서 찾기
2. 개발자 모드를 확인하고 화면을 한 번 보기
3. 에이전트용 서버를 켜고 에이전트 초대하기

이 설정은 아직 모의 아이폰으로만 테스트했어요. 중간에 막히면 [직접 연결](docs/start/connect.md)하세요. 설정 >
개인정보 보호 및 보안에 개발자 모드가 보이지 않을 때는 케이블이 한 번 필요해요. [설정이 하는 일 모두 보기](docs/reference/setup.md)

아이폰 없이 서버만 시험하려면 Tailscale을 켜고 `ohand serve --fake`를 실행하세요. 그다음 `ohand invite`를 실행하고,
[나온 글을 에이전트에게 전하세요](docs/access.md#invite-an-agent).

## 안전

- `ohand`와 MCP 서버는 [보호 목록](docs/access.md#protected-apps)에 있는 앱을 조작하지 않습니다. 처음부터 여러 은행 앱과 결제
  앱이 들어 있습니다. 러너로 조작할 때는 이 목록이 적용되지 않습니다. 초대나 승인은 MCP 서버에만 필요합니다.
- 에이전트는 `ohand serve`를 실행하는 곳과 다른 컴퓨터나 다른 사용자 계정에서 실행해야 합니다. 그러지 않으면 에이전트가
  스스로를 초대할 수 있습니다.
- 페어링 파일이 있으면 누구나 아이폰을 조작할 수 있습니다. 비밀번호처럼 보관해야 합니다.
- 러너에도 로그인이 없습니다. 직접 관리하지 않는 네트워크에는 절대 열면 안 됩니다.
- 화면의 글이 에이전트에게 명령을 내리려 할 수 있습니다. 메시지, 결제, 계정 변경은 직접 확인해야 합니다.

에이전트에게 맡기기 전에 [안전 문서](docs/safety.md)를 읽으세요.

## 문서

[전체 문서 목록](docs/README.md)에 시작하기, 안내, 참조, 안전, 기여 방법이 순서대로 있어요. 문서는 영어로 되어 있어요.

## 라이선스

[MIT](LICENSE). [idevice](https://github.com/jkcoxson/idevice)와
[WebDriverAgent](https://github.com/appium/WebDriverAgent)를 사용해요. [사용한 프로젝트의 라이선스](LICENSES)
