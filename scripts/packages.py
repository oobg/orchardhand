#!/usr/bin/env python3
"""Write package manager drafts from a verified release. Never uploads anything.

    python3 scripts/packages.py path/to/SHA256SUMS new-output-folder
"""

import json
import re
import subprocess
import sys
from pathlib import Path

REPO = "https://github.com/oobg/orchardhand"
DESCRIPTION = "Control an iPhone from the command line or an AI agent over Tailscale"


def drafts(version, sums):
    base = f"{REPO}/releases/download/v{version}"
    formula = f'''class Orchardhand < Formula
  desc "{DESCRIPTION}"
  homepage "{REPO}"
  version "{version}"
  license "MIT"
'''
    for system, target in [("macos", "apple-darwin"), ("linux", "unknown-linux-gnu")]:
        formula += f"\n  on_{system} do\n"
        for cpu, arch in [("arm", "aarch64"), ("intel", "x86_64")]:
            name = f"ohand-{arch}-{target}.tar.gz"
            formula += f'''    on_{cpu} do
      url "{base}/{name}"
      sha256 "{sums[name]}"
    end
'''
        formula += "  end\n"
    formula += '''
  def install
    bin.install "ohand"
    doc.install "LICENSE", "LICENSES.txt", "LICENSES-rust.html"
  end

  test do
    assert_equal "ohand #{version}", shell_output("#{bin}/ohand --version").strip
  end
end
'''
    archive = "ohand-x86_64-pc-windows-msvc.zip"
    url, digest = f"{base}/{archive}", sums[archive]
    scoop = {
        "version": version,
        "description": DESCRIPTION,
        "homepage": REPO,
        "license": "MIT",
        "architecture": {"64bit": {"url": url, "hash": digest}},
        "bin": "ohand.exe",
    }
    prefix = f"manifests/o/oobg/orchardhand/{version}/oobg.orchardhand"
    common = f'PackageIdentifier: oobg.orchardhand\nPackageVersion: "{version}"\n'

    def manifest(kind, fields):
        return common + fields + f"ManifestType: {kind}\nManifestVersion: 1.28.0\n"

    return {
        "Formula/orchardhand.rb": formula,
        "bucket/orchardhand.json": json.dumps(scoop, indent=4) + "\n",
        f"{prefix}.yaml": manifest("version", "DefaultLocale: en-US\n"),
        f"{prefix}.locale.en-US.yaml": manifest("defaultLocale", f"""PackageLocale: en-US
Publisher: oobg
PackageName: orchardhand
PackageUrl: {REPO}
License: MIT
LicenseUrl: {REPO}/blob/v{version}/LICENSE
ShortDescription: {DESCRIPTION}
"""),
        f"{prefix}.installer.yaml": manifest("installer", f"""InstallerType: zip
NestedInstallerType: portable
NestedInstallerFiles:
  - RelativeFilePath: ohand.exe
    PortableCommandAlias: ohand
Installers:
  - Architecture: x64
    InstallerUrl: {url}
    InstallerSha256: "{digest.upper()}"
"""),
    }


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    checksums, output = map(Path, sys.argv[1:])
    sums = {}
    for line in checksums.read_text("utf-8").splitlines():
        match = re.fullmatch(r"([0-9a-f]{64})  (ohand-[\w.-]+)", line)
        if not match or match[2] in sums:
            sys.exit("invalid or duplicate entry in SHA256SUMS")
        sums[match[2]] = match[1]
    if len(sums) != 5:
        sys.exit("expected five release archives in SHA256SUMS")
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version=1"],
        cwd=Path(__file__).resolve().parent.parent)
    package, = json.loads(metadata)["packages"]
    try:
        files = drafts(package["version"], sums)
    except KeyError as missing:
        sys.exit(f"missing checksum for {missing}")
    output.mkdir()
    for name, content in files.items():
        path = output / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content.encode("utf-8"))


if __name__ == "__main__":
    main()
