# 서버와 설치 스크립트를 만들 때 참고한 것

`ohand serve`와 설치 스크립트는 비슷한 도구의 코드를 보지 않고 만들었다. 확인한 날짜는 2026-12-24다.

## 이 저장소

- 커밋 `84289b0`의 `src/`, `tests/`, `scripts/`, CI, `README.md`, `docs/security.md`
- 열지 않은 것: `docs/droidpod-parity.md`, 문서에 링크된 다른 아이폰 조작 도구, 다른 브랜치와 작업 폴더
- 예외: `main`과 합치면서 `docs/clean-room.md`를 한 번 읽었다. 다른 도구의 소스는 없고, 동작을 설명한 문장 두 개(셀룰러에서의 연결 유지, 붙여넣기 허용 창)가 있었다. 서버를 다 만든 뒤였고 코드에 반영하지 않았다

## 규격과 공식 문서

| 주제 | 문서 | 쓴 곳 |
| --- | --- | --- |
| MCP 전송 | [2026-07-28 Streamable HTTP](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http) | Origin 검사, 세션 없음 |
| MCP 도구 | [2026-07-28 Tools](https://modelcontextprotocol.io/specification/2026-07-28/server/tools), [Schema](https://modelcontextprotocol.io/specification/2026-07-28/schema) | `isError`, `structuredContent`, 도구 표시 |
| Tailscale 주소 | [IP and DNS addresses](https://tailscale.com/docs/concepts/ip-and-dns-addresses), [Reserved IP addresses](https://tailscale.com/docs/reference/reserved-ip-addresses), [100.x addresses](https://tailscale.com/kb/1015/100.x-addresses) | 범위, 예약 구간, 다른 VPN과의 충돌 |
| Tailscale 모드 | [Userspace networking](https://tailscale.com/kb/1112/userspace-networking), [MagicDNS](https://tailscale.com/kb/1054/magicdns), [CLI](https://tailscale.com/kb/1080/cli) | 지원하지 않는 모드, `--allow-host` |
| launchd | [Creating Launch Daemons and Agents](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html), macOS 27의 `launchd.plist(5)`, `launchctl(1)`, `plutil(1)` | `install.sh` |
| systemd | [systemd.unit(5)](https://man7.org/linux/man-pages/man5/systemd.unit.5.html), [systemd.service(5)](https://man7.org/linux/man-pages/man5/systemd.service.5.html), [loginctl(1)](https://man7.org/linux/man-pages/man1/loginctl.1.html) | `install.sh` |
| 작업 스케줄러 | [New-ScheduledTaskTrigger](https://learn.microsoft.com/powershell/module/scheduledtasks/new-scheduledtasktrigger), [New-ScheduledTaskSettingsSet](https://learn.microsoft.com/powershell/module/scheduledtasks/new-scheduledtasksettingsset), [Register-ScheduledTask](https://learn.microsoft.com/powershell/module/scheduledtasks/register-scheduledtask) | `install.ps1` |

## 라이브러리의 문서와 소스

- [rmcp 3.17.0](https://github.com/modelcontextprotocol/rust-sdk) (공식 Rust MCP SDK): Streamable HTTP 서버의 설정과 Host·Origin 검사 코드, 시험
- [if-addrs 0.16.0](https://github.com/messense/if-addrs): 네트워크 주소 목록. Windows에서는 어댑터의 표시 이름(FriendlyName)을 준다
- [reqwest 0.12.28](https://github.com/seanmonstar/reqwest): 자동 재전송 정책
- axum 0.8: 서버와 `Listener`
- [MCP Inspector](https://github.com/modelcontextprotocol/inspector): 소스는 보지 않았다. 공식 클라이언트로 접속되는지 확인하는 데만 썼다

## 문서로 확인하지 못해 시험이나 추정에 기댄 것

- Windows에서 Tailscale 어댑터 이름이 `Tailscale`로 시작한다는 점. 공식 문서에서 찾지 못했다. 다르면 서버는 시작하지 않는다.
- 관리자가 아닌 사용자가 로그온 작업을 등록할 수 있는지. `schtasks` 문서는 관리자만 된다고 적고, PowerShell 문서에는 언급이 없다. CI에서 일반 사용자로 시험했고 등록됐다.

## Login and access control

Written without looking at similar tools or their documentation. Checked on 2026-12-24.

| Topic | Source | Used for |
| --- | --- | --- |
| MCP | [2026-07-28 Authorization](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization) | everything in `login.rs` |
| OAuth 2.1 | [draft-ietf-oauth-v2-1](https://datatracker.ietf.org/doc/draft-ietf-oauth-v2-1/), [RFC 7636](https://www.rfc-editor.org/rfc/rfc7636) (PKCE), [RFC 8252](https://www.rfc-editor.org/rfc/rfc8252) (loopback) | codes, tokens, redirects |
| Clients | [draft-ietf-oauth-client-id-metadata-document](https://datatracker.ietf.org/doc/draft-ietf-oauth-client-id-metadata-document/), [RFC 7591](https://www.rfc-editor.org/rfc/rfc7591) | both ways to register |
| Discovery and audience | [RFC 8414](https://www.rfc-editor.org/rfc/rfc8414), [RFC 9728](https://www.rfc-editor.org/rfc/rfc9728), [RFC 8707](https://www.rfc-editor.org/rfc/rfc8707), [RFC 9207](https://www.rfc-editor.org/rfc/rfc9207) | metadata, `resource`, `iss` |
| Private addresses | IANA special-purpose registries for [IPv4](https://www.iana.org/assignments/iana-ipv4-special-registry) and [IPv6](https://www.iana.org/assignments/iana-ipv6-special-registry) | fetching metadata documents |
| Windows permissions | [icacls](https://learn.microsoft.com/windows-server/administration/windows-commands/icacls) | `private.rs` |
| A real client | [Claude Code's metadata document](https://claude.ai/oauth/claude-code-client-metadata) | `localhost` without a port |
| Bundle IDs | Apple's iTunes Search API. `com.apple.Passbook` and `com.apple.Preferences` are from memory | recommended protected apps |

Libraries:

- [oxide-auth 0.6.1](https://github.com/HeroicKatora/oxide-auth) was reviewed and not used. It has no resource
  indicators, refresh token reuse detection or client registration, so most of the login would still be our own code.
- rmcp's `auth` feature is for clients only.
- sha2, subtle and getrandom do the hashing, constant-time comparison and randomness. rustls does HTTPS.
- The official [TypeScript SDK](https://github.com/modelcontextprotocol/typescript-sdk) 1.32.3 was used as a test client.

## Connection to the control module

Written from `src/control/` on the branches `oobg/cleanroom-control` and `oobg/control-without-developer-mode`, their pull
request texts and `docs/spec/sources-control.md`. No other implementation was read.
