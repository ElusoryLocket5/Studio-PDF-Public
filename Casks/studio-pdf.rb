cask "studio-pdf" do
  version "3.0.0"
  sha256 "fe786a364b2a8bccb4746d4765020e636b7f3b527ab4b860c4777e155c610b96"

  url "https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v#{version}/Studio-PDF-#{version}-universale.dmg"
  name "Studio PDF"
  desc "PDF editor with local OCR, signatures and document comparison"
  homepage "https://github.com/ElusoryLocket5/Studio-PDF-Public"

  auto_updates true
  depends_on macos: :ventura

  app "Studio PDF.app"
end
