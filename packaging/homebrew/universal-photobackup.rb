cask "universal-photobackup" do
  version "0.1.3"
  sha256 :no_check

  url "https://github.com/starfreck/Universal-PhotoBackup/releases/download/v#{version}/UniversalPhotoBackup-macOS.dmg"
  name "Universal PhotoBackup"
  desc "Fast, incremental raw iPhone photo & video backup powered by Rust, idevice AFC, and BLAKE3"
  homepage "https://github.com/starfreck/Universal-PhotoBackup"

  depends_on macos: ">= :tahoe"

  app "Universal PhotoBackup.app"
end
