# Sources of the specification

What was and was not read while writing the [device control specification](device-control.md).

- Original: [HyunSeob/iphone-cli](https://github.com/HyunSeob/iphone-cli) (MIT)
- Commit: `8f644e27e146fd26bf14fa998445b08afdb6877d`
- Date read: 2026-12-24
- How: the repository was not cloned. Only the files below were fetched one by one through the GitHub API.

## Documents read

| Document | Part read |
|---|---|
| [README.md](https://github.com/HyunSeob/iphone-cli/blob/8f644e27e146fd26bf14fa998445b08afdb6877d/README.md) | All |
| [README.ko.md](https://github.com/HyunSeob/iphone-cli/blob/8f644e27e146fd26bf14fa998445b08afdb6877d/README.ko.md) | Headings, supported range, recording, speed, limits. The rest of the text was not read |
| [docs/onboarding.md](https://github.com/HyunSeob/iphone-cli/blob/8f644e27e146fd26bf14fa998445b08afdb6877d/docs/onboarding.md) | All |
| [docs/tested-devices.md](https://github.com/HyunSeob/iphone-cli/blob/8f644e27e146fd26bf14fa998445b08afdb6877d/docs/tested-devices.md) | All |
| [skills/iph/SKILL.md](https://github.com/HyunSeob/iphone-cli/blob/8f644e27e146fd26bf14fa998445b08afdb6877d/skills/iph/SKILL.md) | All |

## Issues read

Issues are not tied to a commit, so what counts is their content on the date read. The headings were read first, and then only the sections with symptoms. Lines that mention code were filtered out by keyword, but some remained. Comments were not read.

| Issue | Part read | Part skipped |
|---|---|---|
| [#2](https://github.com/HyunSeob/iphone-cli/issues/2) | Environment, symptoms, attempts that did not help | Workaround, questions |
| [#3](https://github.com/HyunSeob/iphone-cli/issues/3) | Environment, symptoms, result of connecting directly, how to reproduce | Questions, diagnostic file |
| [#5](https://github.com/HyunSeob/iphone-cli/issues/5) | Summary, environment, how to reproduce, result | Explanation of code, proposal |
| [#17](https://github.com/HyunSeob/iphone-cli/issues/17) | Environment, symptoms 1 and 3. Only the titles of 2 and 4 | Text of 2 and 4, fix, references |
| [#27](https://github.com/HyunSeob/iphone-cli/issues/27) | Environment, measurements, items 1 to 3 and 6 to 7 | Text of 4 to 5, what was seen in the code, references |
| [#31](https://github.com/HyunSeob/iphone-cli/issues/31) | Environment, symptoms, further observations, how to reproduce | Attachments |

## Not read

- Source, tests, scripts, commit contents, pull request descriptions and diffs
- `docs/how-it-works.md`. An allowed document linked to it, but it was not opened.
- `AGENTS.md`, `CLAUDE.md`
- Issue comments and attachments, the website, released executables
- The original tool was not installed or run, and no command was sent to an iPhone.

## Exposure to implementation details

The allowed documents and issues also contained some internal structure and implementation names, which the author of the specification saw. They were left out of the specification. To keep them from whoever implements it, what was seen is not spelled out here but reported separately to the coordinator. The author of the specification does not implement it.
