#!/usr/bin/env python3
"""Generate exact-hash Scoop, Winget, Homebrew Cask, and AUR manifests from SHA256SUMS.txt."""

import argparse
import json
from pathlib import Path

REPO = "SulkBash/ScreenToSearch"
BASE_URL = f"https://github.com/{REPO}/releases/download"


def parse_sums(path: Path) -> dict[str, str]:
    sums: dict[str, str] = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        parts = line.strip().split()
        if len(parts) >= 2:
            sums[parts[1].lstrip("*")] = parts[0].lower()
    return sums


def write_scoop(out_dir: Path, version: str, sums: dict[str, str]) -> None:
    win_zip = "ScreenToSearch-win-x64.zip"
    if win_zip not in sums:
        return
    manifest = {
        "version": version,
        "description": "Hold a shortcut key to freeze your screen, select text locally (PP-OCRv6), copy cutouts, pick colors, or scan barcodes and QR codes.",
        "homepage": f"https://github.com/{REPO}",
        "license": "MIT",
        "architecture": {
            "64bit": {
                "url": f"{BASE_URL}/v{version}/{win_zip}",
                "hash": sums[win_zip],
            }
        },
        "shortcuts": [["ScreenToSearch.exe", "Screen to Search"]],
        "checkver": "github",
        "autoupdate": {
            "architecture": {
                "64bit": {
                    "url": f"{BASE_URL}/v$version/{win_zip}",
                }
            },
            "hash": {"url": "$baseurl/SHA256SUMS.txt"},
        },
    }
    dest = out_dir / "scoop" / "screen-to-search.json"
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_text(json.dumps(manifest, indent=4) + "\n", encoding="utf-8")


def write_winget(out_dir: Path, version: str, sums: dict[str, str]) -> None:
    setup = "ScreenToSearch-Setup-win-x64.exe"
    if setup not in sums:
        return
    winget_dir = out_dir / "winget" / "SulkBash" / "ScreenToSearch" / version
    winget_dir.mkdir(parents=True, exist_ok=True)
    sha_upper = sums[setup].upper()

    (winget_dir / "SulkBash.ScreenToSearch.yaml").write_text(
        f"""PackageIdentifier: SulkBash.ScreenToSearch
PackageVersion: {version}
DefaultLocale: en-US
ManifestType: version
ManifestVersion: 1.6.0
""",
        encoding="utf-8",
    )

    (winget_dir / "SulkBash.ScreenToSearch.installer.yaml").write_text(
        f"""PackageIdentifier: SulkBash.ScreenToSearch
PackageVersion: {version}
InstallerType: inno
Scope: user
UpgradeBehavior: install
Installers:
  - Architecture: x64
    InstallerUrl: {BASE_URL}/v{version}/{setup}
    InstallerSha256: {sha_upper}
ManifestType: installer
ManifestVersion: 1.6.0
""",
        encoding="utf-8",
    )

    (winget_dir / "SulkBash.ScreenToSearch.locale.en-US.yaml").write_text(
        f"""PackageIdentifier: SulkBash.ScreenToSearch
PackageVersion: {version}
PackageLocale: en-US
Publisher: SulkBash
PublisherUrl: https://github.com/{REPO}
PackageName: Screen to Search
PackageUrl: https://github.com/{REPO}
License: MIT
LicenseUrl: https://github.com/{REPO}/blob/main/LICENSE
ShortDescription: Hold a shortcut key to freeze your screen, select text locally, copy cutouts, pick colors, or scan barcodes and QR codes.
Tags:
  - ocr
  - screenshot
  - qr-code
  - barcode
  - color-picker
  - productivity
ReleaseNotesUrl: https://github.com/{REPO}/releases/tag/v{version}
ManifestType: defaultLocale
ManifestVersion: 1.6.0
""",
        encoding="utf-8",
    )


def write_homebrew(out_dir: Path, version: str, sums: dict[str, str]) -> None:
    arm = "ScreenToSearch-macos-arm64.zip"
    intel = "ScreenToSearch-macos-x64.zip"
    if arm not in sums or intel not in sums:
        return
    dest = out_dir / "homebrew" / "screen-to-search.rb"
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_text(
        f"""cask "screen-to-search" do
  arch arm: "arm64", intel: "x64"

  version "{version}"
  sha256 arm:   "{sums[arm]}",
         intel: "{sums[intel]}"

  url "{BASE_URL}/v#{{version}}/ScreenToSearch-macos-#{{arch}}.zip"
  name "Screen to Search"
  desc "Hold a shortcut key to freeze your screen, select text locally, copy cutouts, pick colors, or scan barcodes"
  homepage "https://github.com/{REPO}"

  depends_on macos: ">= :sonoma"

  app "Screen to Search.app"

  caveats <<~EOS
    Screen to Search is distributed without a paid Apple Developer certificate.
    If macOS Gatekeeper warns on first launch, run:
      xattr -dr com.apple.quarantine "/Applications/Screen to Search.app"
  EOS
end
""",
        encoding="utf-8",
    )


def write_aur(out_dir: Path, version: str, sums: dict[str, str]) -> None:
    linux_zip = "ScreenToSearch-linux.zip"
    if linux_zip not in sums:
        return
    template = Path(__file__).resolve().parents[1] / "packaging" / "linux" / "PKGBUILD"
    text = template.read_text(encoding="utf-8")
    lines = [
        f"pkgver={version}" if line.startswith("pkgver=") else line
        for line in text.splitlines()
    ]
    text = "\n".join(lines) + "\n"
    text = text.replace("REPLACE_WITH_LINUX_ZIP_SHA256", sums[linux_zip])
    dest = out_dir / "aur" / "PKGBUILD"
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_text(text, encoding="utf-8")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--version", required=True)
    parser.add_argument("--sums", required=True, type=Path)
    parser.add_argument("--out-dir", required=True, type=Path)
    args = parser.parse_args()

    version = args.version.strip().lstrip("v")
    sums = parse_sums(args.sums)
    args.out_dir.mkdir(parents=True, exist_ok=True)
    write_scoop(args.out_dir, version, sums)
    write_winget(args.out_dir, version, sums)
    write_homebrew(args.out_dir, version, sums)
    write_aur(args.out_dir, version, sums)


if __name__ == "__main__":
    main()
