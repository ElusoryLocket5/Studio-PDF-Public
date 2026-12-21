cask "studio-pdf" do
  version "2.8.9"
  sha256 "185b7ca8e3a37e3ad2246cd2d80c80e2d8356bce86ed0655c6b3b2146d8658f7"

  url "https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v#{version}/Studio-PDF-#{version}-universale.dmg"
  name "Studio PDF"
  desc "PDF editor with local OCR, signatures and document comparison"
  homepage "https://github.com/ElusoryLocket5/Studio-PDF-Public"

  auto_updates true
  depends_on macos: :ventura

  app "Studio PDF.app"
end
