cask "screen-to-search" do
  arch arm: "arm64", intel: "x64"

  version "1.0.0"
  sha256 arm:   "REPLACE_WITH_MACOS_ARM64_SHA256",
         intel: "REPLACE_WITH_MACOS_X64_SHA256"

  url "https://github.com/SulkBash/ScreenToSearch/releases/download/v#{version}/ScreenToSearch-macos-#{arch}.zip"
  name "Screen to Search"
  desc "Hold a shortcut key to freeze your screen, select text locally, copy cutouts, pick colors, or scan barcodes"
  homepage "https://github.com/SulkBash/ScreenToSearch"

  depends_on macos: ">= :sonoma"

  app "Screen to Search.app"

  caveats <<~EOS
    Screen to Search is an independent open-source app distributed without a paid Apple Developer certificate.
    If macOS Gatekeeper warns on first launch, run:
      xattr -dr com.apple.quarantine "/Applications/Screen to Search.app"
  EOS
end
