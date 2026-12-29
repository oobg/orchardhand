# How to contribute

Read the [clean-room rules](../clean-room.md) before starting work.

## Verification and design notes

- [Verification notes](verification.md) cover simulated checks, device coverage and the host-based setup.
- [Device observations](../observations.md), [connection measurements](../feasibility.md) and
  [developer image behavior](../without-ddi.md) record findings from hardware.
- [Control module measurements](../spec/sources-control.md) and [MCP server sources](../spec/sources-server.md)
  document implementation evidence.
- [Phone-local experiments](../phone-local-link.md) describe the limits of the prototypes.

Specifications describe design decisions and open questions. For current behavior, consult the
[command reference](../reference/commands.md).

- [Device control](../spec/device-control.md) and [source history](../clean-room.md#prior-exposure)
- [Screen reading protocol](../spec/screen-reading-protocol.md), [screen tree format](../spec/screen-tree-format.md)
  and [JSON Schema](../spec/screen-tree.schema.json)
- [Web Inspector protocol](../spec/web-inspector-protocol.md)

## Build and test

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
python3 scripts/check-docs.py
```

The automated tests use a simulated iPhone. Every pull request gets a link check, including drafts.
When a pull request is ready for review, changes to ohand run the Rust checks on Linux. On `main`, those changes
run tests and release builds on Linux, Windows and macOS. Documentation and artwork changes skip builds unless the files are embedded in the code or tests.
The Runner Setup app and the test host each build only when their own files change.

`build.rs` gives every build a version from the content of `src` and `Cargo.lock`, so there is no number to raise. A
command from another build waits until the background process has done its request, and then replaces it. If you use two
builds in turns, each change connects to the iPhone again.

To try the control module on your own iPhone, use the [example](../guides/open-connection.md#try-it). Read
[Safety](../safety.md) first.

## Change the documentation

- Write in English, in plain Markdown, with relative links. The exceptions are `README.ko.md` and
  `docs/guides/ask-by-voice.ko.md`, which change together with the English page when a fact there changes.
- Use `페어링` for pairing and `아이폰을 되찾다` for taking the iPhone back.
- Describe only what is in `main`. Link planned work to its issue.
- Keep device coverage, simulated tests and verification procedures in [verification notes](verification.md)
  or the relevant technical reference. Keep both main READMEs focused on getting started.
- A pull request that adds a feature changes the page for it. Change the main README only when the first steps change.
- Link each new guide from the [documentation index](../README.md). Link design and research notes from here.
- Leave out addresses, device identifiers and personal information.

`scripts/check-docs.py` finds broken relative links and headings, and pages that the index does not lead to. It does not
open other websites.

## Make a release

1. Check that `Cargo.toml` and `Cargo.lock` have the intended version. Change them together in a pull request.
   Run the [package checks](packages.md#before-tagging) from a clean checkout.
2. Wait until every check of that commit on `main` has passed. **Only tag such a commit**, because the release builds run no
   tests.
3. Push a tag with the same version, such as `v0.1.0`. This builds the files and makes a draft release with them.
4. [Check the draft](packages.md#check-the-draft) before publishing it as the latest stable release.
   GitHub leaves pre-releases out of the latest release used by the installers and `ohand update`.
5. Handle [package managers](packages.md#package-manager-drafts) separately. The release workflow never submits packages.

Every `ohand` that is out there looks for a new version by itself, so some things have to stay as they are:

- The repository, the name `.github/workflows/release.yml`, tags such as `v0.1.0`, the names of the files, and
  `attestation.json`. An older version refuses anything else.
- `ohand --version`, and `connected` and `reason` in `ohand status --json`. The old version asks the new one with them.
- The settings. **A new version must not write a field that the old one cannot read before it has reached the iPhone
  once**, because the old one may come back.

## Where to write what

| Folder | For |
| --- | --- |
| `docs/start` | The first hour with `ohand`, in order |
| `docs/guides` | One task per page |
| `docs/reference` | Complete lists: commands, results, fields |
| `docs/spec` | Goals and protocols for whoever implements a feature |
| `docs/contributors` | How we work |

Records of tests and measurements keep their wording and numbers. Add later results as a note with a link.
