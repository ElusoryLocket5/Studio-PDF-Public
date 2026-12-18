cask "studio-pdf" do
  version "2.8.7"
  sha256 "47665135e3b36d0f1269bf71c22a89e5ae55ac5764a4685fbd1a372318ea4a43"

  url "https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v#{version}/Studio-PDF-#{version}-universale.dmg"
  name "Studio PDF"
  desc "PDF editor with local OCR, signatures and document comparison"
  homepage "https://github.com/ElusoryLocket5/Studio-PDF-Public"

  auto_updates true
  depends_on macos: :ventura

  app "Studio PDF.app"
end
