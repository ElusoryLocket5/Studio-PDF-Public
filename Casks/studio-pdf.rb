cask "studio-pdf" do
  version "3.0.4"
  sha256 "f96b10cad14d7a375bbf073c3d10ca3529a8d51fb6f9d041c772ba4b0a01a715"

  url "https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v#{version}/Studio-PDF-#{version}-universale.dmg"
  name "Studio PDF"
  desc "PDF editor with local OCR, signatures and document comparison"
  homepage "https://github.com/ElusoryLocket5/Studio-PDF-Public"

  auto_updates true
  depends_on macos: :ventura

  app "Studio PDF.app"
end
