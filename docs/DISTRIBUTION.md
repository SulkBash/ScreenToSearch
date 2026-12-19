# Free ($0) Distribution, Packaging & Signing Guide

Everything in Screen to Search's release pipeline is built to cost **$0**.

## 1. Automated Release Artifacts (Already Wired in CI)
Tagging a release (`git tag vX.Y.Z && git push --tags`) triggers [release.yml](../.github/workflows/release.yml) and automatically produces:
- **Windows:**
  - `ScreenToSearch-Setup-win-x64.exe` — Per-user Inno Setup installer (no admin UAC prompt, Start Menu shortcut, clean upgrade/uninstall).
  - `ScreenToSearch-win-x64.zip` — Compact portable archive.
- **macOS:**
  - `ScreenToSearch-macos-arm64.zip` (Apple Silicon) & `ScreenToSearch-macos-x64.zip` (Intel).
- **Linux:**
  - `ScreenToSearch-linux-amd64.deb` — Ready-to-install Debian/Ubuntu package (`sudo apt install ./ScreenToSearch-linux-amd64.deb`).
  - `ScreenToSearch-linux.zip` — Portable archive with bundled native Rust `OcrHelper`, `libonnxruntime.so`, and PP-OCRv6 models.
- **Integrity & Provenance:**
  - `SHA256SUMS.txt` (verified by the built-in Windows one-click updater).
  - **GitHub Artifact Attestations** (`actions/attest-build-provenance@v2`, free for public repos).
  - `package-manifests.zip` containing ready-to-publish **Winget**, **Scoop**, **Homebrew Cask**, and **AUR `PKGBUILD`** files with exact SHA-256 hashes.

---

## 2. Free Package Managers ($0)

### Scoop (Windows)
Users can already install directly from this repo:
```powershell
scoop install https://raw.githubusercontent.com/SulkBash/ScreenToSearch/main/packaging/scoop/screen-to-search.json
```
Or submit `packaging/scoop/screen-to-search.json` to the official `ScoopInstaller/Extras` bucket (it already includes `checkver` + `autoupdate` against `SHA256SUMS.txt`).

### Winget (Windows)
1. Download `package-manifests.zip` from the GitHub Release workflow run.
2. Submit the generated `winget/SulkBash/ScreenToSearch/<version>/` folder via PR to `microsoft/winget-pkgs` (or automate future PRs with `wingetcreate submit`).
3. Once merged, users install with: `winget install SulkBash.ScreenToSearch`.

### Homebrew Cask (macOS — No $99 Apple Developer Account Needed)
1. Create a free public repo named `SulkBash/homebrew-tap` with `Casks/screen-to-search.rb` copied from `package-manifests.zip`.
2. Users install with:
   ```sh
   brew install --cask sulkbash/tap/screen-to-search
   ```
   The cask includes a clear note for removing quarantine (`xattr -dr com.apple.quarantine "/Applications/Screen to Search.app"`) on unsigned open-source builds.

### Linux (.deb, AUR, Flatpak)
- **Debian / Ubuntu:** Attach `ScreenToSearch-linux-amd64.deb` directly on GitHub Releases.
- **Arch Linux (AUR):** Push the generated `aur/PKGBUILD` (+ `.SRCINFO` via `makepkg --printsrcinfo > .SRCINFO`) to `ssh://aur@aur.archlinux.org/screen-to-search-bin.git`.
- **Flatpak:** Build locally or submit [packaging/linux/org.screentosearch.ScreenToSearch.yml](../packaging/linux/org.screentosearch.ScreenToSearch.yml) to Flathub (free).

---

## 3. Free Windows Code Signing via SignPath.io Foundation ($0)
[SignPath Foundation](https://signpath.org/) provides **100% free EV/OV code signing** for qualifying open-source projects, removing Windows SmartScreen warnings:
1. Apply at https://signpath.org/ (requires a public repo, OSI license like MIT, and reproducible GitHub Actions builds — all of which this repo already has).
2. Add your free SignPath credentials to GitHub Repository Secrets:
   - `SIGNPATH_API_TOKEN`
   - `SIGNPATH_ORG_ID`
   - `SIGNPATH_PROJECT_SLUG` (e.g. `screen-to-search`)
   - `SIGNPATH_SIGNING_POLICY_SLUG` (e.g. `release-signing`)
3. [release.yml](../.github/workflows/release.yml) already checks `if: ${{ secrets.SIGNPATH_API_TOKEN != '' }}` — when the secret is absent, the workflow runs completely free with zero errors; once added, Windows binaries are signed automatically on tagged releases.
