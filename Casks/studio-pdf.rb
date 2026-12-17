cask "studio-pdf" do
  version "2.8.3"
  sha256 "9848b59282ecda51f2b897ff3d255ab2431875c27c97aedc5977c326c2789866"

  url "https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v#{version}/Studio-PDF-#{version}-universale.dmg"
  name "Studio PDF"
  desc "PDF editor with local OCR, signatures and document comparison"
  homepage "https://github.com/ElusoryLocket5/Studio-PDF-Public"

  auto_updates true
  depends_on macos: :ventura

  app "Studio PDF.app"
end
