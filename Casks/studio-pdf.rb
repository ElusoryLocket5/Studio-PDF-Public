cask "studio-pdf" do
  version "2.9.0"
  sha256 "b4c9230a09c4a3187812a92a8a529b6b126de53f200c8e0258ef4c0ad301cf6c"

  url "https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v#{version}/Studio-PDF-#{version}-universale.dmg"
  name "Studio PDF"
  desc "PDF editor with local OCR, signatures and document comparison"
  homepage "https://github.com/ElusoryLocket5/Studio-PDF-Public"

  auto_updates true
  depends_on macos: :ventura

  app "Studio PDF.app"
end
