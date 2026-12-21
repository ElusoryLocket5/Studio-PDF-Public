cask "studio-pdf" do
  version "2.9.3"
  sha256 "9ed64aaf7ceaf3de0b4b558035039334e5849a73cf0c79f0b39fb6af54af3d4e"

  url "https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v#{version}/Studio-PDF-#{version}-universale.dmg"
  name "Studio PDF"
  desc "PDF editor with local OCR, signatures and document comparison"
  homepage "https://github.com/ElusoryLocket5/Studio-PDF-Public"

  auto_updates true
  depends_on macos: :ventura

  app "Studio PDF.app"
end
