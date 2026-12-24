# Sources for the server and the install scripts

`ohand serve` and the install scripts were written without looking at the code of similar tools. Checked on 2026-12-24.

## This repository

- `src/`, `tests/`, `scripts/`, CI, `README.md` and `docs/security.md` of commit `84289b0`
- Not opened: `docs/droidpod-parity.md`, other tools for controlling an iPhone that the documents link to, other branches and working folders
- Exception: `docs/clean-room.md` was read once while merging `main`. It has no source of other tools, but two sentences about behavior (keeping a connection on cellular, and the question to allow a paste). The server was finished by then, and nothing of it went into the code

## Specifications and official documentation

| Topic | Document | Used for |
| --- | --- | --- |
| MCP transport | [2026-07-28 Streamable HTTP](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http) | Origin check, no sessions |
| MCP tools | [2026-07-28 Tools](https://modelcontextprotocol.io/specification/2026-07-28/server/tools), [Schema](https://modelcontextprotocol.io/specification/2026-07-28/schema) | `isError`, `structuredContent`, tool annotations |
| Tailscale addresses | [IP and DNS addresses](https://tailscale.com/docs/concepts/ip-and-dns-addresses), [Reserved IP addresses](https://tailscale.com/docs/reference/reserved-ip-addresses), [100.x addresses](https://tailscale.com/kb/1015/100.x-addresses) | ranges, reserved parts, conflicts with other VPNs |
| Tailscale modes | [Userspace networking](https://tailscale.com/kb/1112/userspace-networking), [MagicDNS](https://tailscale.com/kb/1054/magicdns), [CLI](https://tailscale.com/kb/1080/cli) | modes that are not supported, `--allow-host` |
| launchd | [Creating Launch Daemons and Agents](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html), `launchd.plist(5)`, `launchctl(1)` and `plutil(1)` of macOS 27 | `install.sh` |
| systemd | [systemd.unit(5)](https://man7.org/linux/man-pages/man5/systemd.unit.5.html), [systemd.service(5)](https://man7.org/linux/man-pages/man5/systemd.service.5.html), [loginctl(1)](https://man7.org/linux/man-pages/man1/loginctl.1.html) | `install.sh` |
| Task Scheduler | [New-ScheduledTaskTrigger](https://learn.microsoft.com/powershell/module/scheduledtasks/new-scheduledtasktrigger), [New-ScheduledTaskSettingsSet](https://learn.microsoft.com/powershell/module/scheduledtasks/new-scheduledtasksettingsset), [Register-ScheduledTask](https://learn.microsoft.com/powershell/module/scheduledtasks/register-scheduledtask) | `install.ps1` |

## Documentation and source of libraries

- [rmcp 3.17.0](https://github.com/modelcontextprotocol/rust-sdk) (the official Rust MCP SDK): settings of the Streamable HTTP server, the code that checks Host and Origin, and its tests
- [if-addrs 0.16.0](https://github.com/messense/if-addrs): the list of network addresses. On Windows it gives the display name of the adapter (FriendlyName)
- [reqwest 0.12.28](https://github.com/seanmonstar/reqwest): when it repeats a request by itself
- axum 0.8: the server and `Listener`
- [MCP Inspector](https://github.com/modelcontextprotocol/inspector): its source was not read. It was only used to check that an official client can connect

## Not found in documents, so it rests on tests or assumptions

- That the name of the Tailscale adapter on Windows starts with `Tailscale`. We did not find it in the official documentation. If it differs, the server does not start.
- Whether a user who is not an administrator can register a logon task. The `schtasks` documentation says that only administrators can, and the PowerShell documentation does not mention it. In CI we tried it as a normal user, and it was registered.

## Login and access control

Written without looking at similar tools or their documentation. Checked on 2026-12-24.

| Topic | Source | Used for |
| --- | --- | --- |
| MCP | [2026-07-28 Authorization](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization) | everything in `login.rs` |
| OAuth 2.1 | [draft-ietf-oauth-v2-1](https://datatracker.ietf.org/doc/draft-ietf-oauth-v2-1/), [RFC 7636](https://www.rfc-editor.org/rfc/rfc7636) (PKCE), [RFC 8252](https://www.rfc-editor.org/rfc/rfc8252) (loopback) | codes, tokens, redirects |
| Clients | [draft-ietf-oauth-client-id-metadata-document](https://datatracker.ietf.org/doc/draft-ietf-oauth-client-id-metadata-document/), [RFC 7591](https://www.rfc-editor.org/rfc/rfc7591) | both ways to register |
| Discovery and audience | [RFC 8414](https://www.rfc-editor.org/rfc/rfc8414), [RFC 9728](https://www.rfc-editor.org/rfc/rfc9728), [RFC 8707](https://www.rfc-editor.org/rfc/rfc8707), [RFC 9207](https://www.rfc-editor.org/rfc/rfc9207) | metadata, `resource`, `iss` |
| Invitations | [OpenID for Verifiable Credential Issuance 1.0](https://openid.net/specs/openid-4-verifiable-credential-issuance-1_0.html), sections 4.1.1 and 6.1 | only the name of the grant and its parameter |
| Private addresses | IANA special-purpose registries for [IPv4](https://www.iana.org/assignments/iana-ipv4-special-registry) and [IPv6](https://www.iana.org/assignments/iana-ipv6-special-registry) | fetching metadata documents |
| Windows permissions | [icacls](https://learn.microsoft.com/windows-server/administration/windows-commands/icacls) | `private.rs` |
| A real client | [Claude Code's metadata document](https://claude.ai/oauth/claude-code-client-metadata) | `localhost` without a port |
| Bundle IDs | Apple's iTunes Search API. `com.apple.Passbook` and `com.apple.Preferences` are from memory | recommended protected apps |

Libraries:

- [oxide-auth 0.6.1](https://github.com/HeroicKatora/oxide-auth) was reviewed and not used. It has no resource
  indicators, refresh token reuse detection or client registration, so most of the login would still be our own code.
- rmcp's `auth` feature is for clients only.
- sha2, subtle and getrandom do the hashing, constant-time comparison and randomness. rustls does HTTPS, and rcgen makes the certificates.
- The official [TypeScript SDK](https://github.com/modelcontextprotocol/typescript-sdk) 1.32.3 was used as a test client.

## Connection to the control module

Written from `src/control/` on the branches `oobg/cleanroom-control` and `oobg/control-without-developer-mode`, their pull
request texts and `docs/spec/sources-control.md`. No other implementation was read.
