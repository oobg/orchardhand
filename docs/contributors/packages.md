# Check release packages

## Before tagging

Use the same clean checkout as for the [release](README.md#make-a-release). Check the archive contents,
then have Cargo build the unpacked crate without uploading it.

```sh
cargo package --locked --list
cargo publish --locked --dry-run
```

The crate is `orchardhand` and the command is `ohand`. Keep both installers in the crate because the
program embeds them. A Git dependency can pass CI and still block publication. Use a
[registry version](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#multiple-locations)
that includes the changes the binary needs. The dry run does not reserve the name or check upload rights.

Check the **Release** workflow's license job on the ready pull request. To repeat it locally, run
`python3 scripts/licenses.py TARGET` for each target in [release.yml](../../.github/workflows/release.yml).
Resolve any missing texts before tagging.

## Check the draft

Download all seven assets from the draft into an empty directory. Use the checkout at the tag.
For example, in Bash, with GitHub CLI access to drafts, run

```sh
export OHAND_RELEASE_DIR="$(mktemp -d)"
gh release download v0.1.0 --repo oobg/orchardhand --dir "$OHAND_RELEASE_DIR"
cargo test --locked --lib cli::update::tests::verify_release_draft -- --ignored --exact
```

Expect **one passing test**. It checks the five archives against `SHA256SUMS` and runs the
[`ohand update` verifier](../cli.md#install-a-new-version) on each archive with `attestation.json`.
This checks the file name, digest, workflow and tag without installing anything. A local build cannot
supply this evidence. For [#221](https://github.com/oobg/orchardhand/issues/221), a live upgrade
from 0.1.0 also needs a later stable release.

Inspect the release notes and archive roots. Each archive should have `LICENSE`, `LICENSES.txt`,
`LICENSES-rust.html` and `ohand` (`ohand.exe` on Windows). After publication, confirm that
`releases/latest` leads to the expected tag and try the [installers](../start/install.md#install-without-building)
in clean user accounts. Check `ohand --version` and `ohand update`.

## Package manager drafts

From the same checkout, use the verified checksums and a new output directory outside the repository.
The [generator](../../scripts/packages.py) reads the version from Cargo and writes local files only.
Wait until the versioned download URLs are public to test the packages.

```sh
python3 scripts/packages.py "$OHAND_RELEASE_DIR/SHA256SUMS" "$OHAND_RELEASE_DIR/drafts"
```

- **Homebrew** — Put `Formula/orchardhand.rb` in a [tap](https://docs.brew.sh/How-to-Create-and-Maintain-a-Tap).
  The formula uses the matching macOS or Linux tarball on ARM64 and x86-64. Run `brew audit`, `brew install`
  and `brew test` with the tap's full formula name on each supported system.
- **WinGet** — Review the proposed ID `oobg.orchardhand` and publisher. Keep the
  [version, default locale and installer manifests](https://learn.microsoft.com/windows/package-manager/package/manifest)
  together. The x64 ZIP contains the [portable command](https://github.com/microsoft/winget-pkgs/blob/master/doc/manifest/schema/1.28.0/installer.md)
  `ohand.exe` at its root. Run `winget validate --manifest <version-folder>` and test a local installation.
- **Scoop** — Check [the manifest](https://github.com/ScoopInstaller/Scoop/wiki/App-Manifests) in
  `bucket/orchardhand.json`. Its `64bit` entry uses the same ZIP and SHA-256 as WinGet.
  Test with `scoop install .\bucket\orchardhand.json` from the drafts directory.

Test each manager separately. Check the version, the license files and removal. Let the manager own
the executable. Running an install script as part of a package could create a second installation.
