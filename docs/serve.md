# MCP 서버와 설치

`ohand serve`는 AI 에이전트가 아이폰을 조작할 수 있게 하는 상주 MCP 서버다. macOS, Linux, Windows에서 그대로 실행된다.

> 에이전트마다 승인이 필요하다. 연결, 권한, 보호할 앱, 일시 정지는 [Login and access control](access.md)(영어)에 있다.

## 실행

```sh
ohand serve --fake                          # 가짜 아이폰으로 시험
ohand serve --fake --allow-host my-mac.example.ts.net   # MagicDNS 이름으로도 접속

# 케이블로 연결한 아이폰
ohand serve --allow-host my-mac.example.ts.net --tls-cert my-mac.crt --tls-key my-mac.key
# 네트워크로 연결한 아이폰
ohand --pairing-file ~/iphone.plist --host <아이폰 Tailscale IP> serve \
  --allow-host my-mac.example.ts.net --tls-cert my-mac.crt --tls-key my-mac.key
```

A real iPhone needs a certificate. Making one publishes the computer's name, so read [HTTPS](access.md#https) first.

The server prints its address, such as `https://my-mac.example.ts.net:7717/mcp`. Add it to the agent's MCP settings as Streamable HTTP. The agent opens a page with a number, and you run `ohand approve <number>`. 아이폰에는 에이전트가 처음 요청할 때 접속한다.

클라우드 서버에서는 케이블을 쓸 수 없으므로 `--host`와 `--pairing-file`을 준다. Windows에서는 방화벽이 들어오는 연결을 막을 수 있다. 허용하려면 관리자 권한이 필요하다.

## 접속 제한

요청은 다음 순서로 확인한다.

1. **듣는 주소.** 이 컴퓨터의 Tailscale 주소 하나에서만 듣는다. `0.0.0.0`, `::`, LAN, `127.0.0.1`은 `--address`로 지정해도 거절한다. Tailscale이 꺼져 있으면 이유를 알리고 시작하지 않는다. 실행 중에 주소가 15초쯤 사라지면 끝낸다.
2. **접속한 쪽의 주소.** Tailscale 범위나 이 컴퓨터가 아니면 HTTP를 읽기 전에 끊는다. 운영체제에 따라 LAN의 컴퓨터가 Tailscale 주소로 패킷을 보낼 수 있기 때문이다. 여기서는 주소 범위만 본다. 같은 100.64.0.0/10을 쓰는 다른 네트워크에서 온 연결은 이 단계에서 걸러지지 않는다.
3. **Host와 Origin.** Host는 듣는 주소와 `--allow-host`로 준 이름만 받고 포트까지 맞아야 한다. Origin이 있으면 같은 주소여야 한다. 악성 웹 페이지가 브라우저를 거쳐 접속하는 것을 막는다.
4. **로그인과 권한.** 승인한 연결의 토큰이 있어야 하고, 도구에 맞는 권한이 있어야 한다. 일시 정지와 보호할 앱은 아이폰을 쓰기 직전과 쓰는 동안에도 확인한다.

The server keeps at most 48 connections from one device and 96 in total. At the limit, it closes the oldest connection
that never had an accepted request, then the oldest idle one. A connection that sends no complete request header within
30 seconds, or no complete body within 15, is closed too.

One agent can use 8 connections at a time, so that others on the same device get through. Further requests get
`503` until one is free.

100.64.0.0/10은 통신사와 다른 VPN도 쓴다. 그래서 들을 주소를 고를 때는 인터페이스도 확인한다. Linux와 Windows는 이름이 `tailscale`로 시작해야 한다. macOS는 VPN 이름이 모두 `utun`이라 Tailscale 전용 IPv6 주소(`fd7a:115c:a1e0::/48`)가 함께 있어야 한다. 인터페이스 이름을 바꿨거나 macOS에서 Tailscale IPv6를 껐으면 시작하지 않는다.

인터페이스가 없는 userspace networking 모드(주로 컨테이너)는 지원하지 않는다. 원래 주소를 그대로 넘기는 subnet router 뒤의 기기도 2번에서 끊긴다.

Each agent can have 4 requests waiting or running, and all agents together 32.

## 도구

| 도구 | 하는 일 |
| --- | --- |
| `iphone_status` | 조작할 수 있는지 확인 |
| `iphone_screenshot` | 화면 사진 |
| `iphone_screen_text` | 화면의 글과 위치. 러너가 있을 때만 |
| `iphone_tap` | 한 점 누르기 |
| `iphone_open_app` | 앱 열기 |
| `iphone_lock` | 화면 끄기 |
| `iphone_enter_text` | 글 넣기 |

조작 결과는 `outcome`으로 구분한다.

| 값 | 뜻 | 다시 해도 되나 |
| --- | --- | --- |
| `sent` | 아이폰에 넘겼다. 아이폰은 입력의 효과를 알려주지 않으므로 화면을 봐야 한다 | - |
| `not_sent` | 아이폰에서 아무 일도 없었다 | 된다 |
| `unknown` | 했을 수도 있다. 보낸 뒤 연결이 끊기거나, 60초 안에 답이 없거나, 사용자가 일시 정지했다 | 화면을 먼저 본다 |

서버는 어떤 경우에도 스스로 다시 하지 않는다. 요청은 한 번에 하나씩 처리한다. 기다리는 동안 에이전트가 떠나면 그 요청은 버리고, 이미 시작한 조작은 끝까지 한다. 사용자가 일시 정지하거나 연결을 끊으면 바로 멈춘다.

지금은 요청할 때마다 아이폰에 새로 접속하므로 느리다. 연결 유지와 새 조작은 다음 단계다.

## 설치

아직 릴리스가 없다. 저장소에서 빌드하거나(Rust 필요), 이미 빌드한 파일을 `--from`으로 준다. CI가 세 OS용 파일을 `ohand-*`로 올린다.

```sh
scripts/install.sh                          # 빌드해서 설치하거나 업데이트
scripts/install.sh --from ./ohand
scripts/install.sh --autostart -- --port 7718   # 로그인할 때 ohand serve --port 7718 실행
scripts/install.sh --no-autostart           # 자동 시작만 해제
scripts/install.sh --uninstall
```

```powershell
scripts\install.ps1
scripts\install.ps1 -From .\ohand.exe -Autostart -ServeArgs '--port','7718'
scripts\install.ps1 -NoAutostart
scripts\install.ps1 -Uninstall
```

- 현재 사용자 폴더에만 설치한다. macOS와 Linux는 `~/.local/bin`, Windows는 `%LOCALAPPDATA%\Programs\orchardhand`다. 관리자 권한은 필요 없고 PATH는 바꾸지 않는다.
- 자동 시작은 고른 경우에만 등록한다. macOS는 launchd, Linux는 systemd 사용자 서비스, Windows는 작업 스케줄러를 쓴다.
- 다시 실행하면 업데이트하고 자동 시작 설정은 유지한다. 실패하면 이전 버전이 남는다.
- The scripts record what they installed, in `~/.config/orchardhand/installed` or
  `%LOCALAPPDATA%\Programs\orchardhand.install.json`. They never run, replace or remove a program, service or task with
  the same name that they did not install, or that was changed since.
- `OHAND_INSTALL_DIR` and `-InstallDir` must be full paths.
- The scripts download nothing. `--from` only checks that the file runs, so use a file you built or got from this
  repository's CI. The first release needs checksums or signatures.
- `scripts/install-runner-macos.sh` fetches WebDriverAgent by tag, not by commit, and a tag can be moved.
- Tailscale이 꺼져 있으면 macOS와 Linux는 30초, Windows는 5분 간격으로 다시 시도한다.
- 자동 시작에는 `OHAND_HOST` 같은 환경 변수가 전달되지 않는다. 필요한 값은 인자로 준다.
- Linux 서버에서 로그아웃한 뒤에도 실행하려면 `loginctl enable-linger`가 필요하다. 스크립트가 대신 하지는 않는다.
- Windows에서는 `ohand serve` 창이 보인다. 창을 닫으면 서버가 멈추고 5분 안에 다시 시작한다. 완전히 끄려면 `-NoAutostart`를 쓴다.
- 제거해도 페어링 파일, 받아 둔 개발자 이미지, [연결 정보와 활동 기록](access.md#where-it-is-stored)은 남는다.
