cask "studio-pdf" do
  version "2.8.2"
  sha256 "26ae9e8619dba8cf707b0e56a12cf2054d074d69b0a22f7094f8ddd378a3be0d"

  url "https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v#{version}/Studio-PDF-#{version}-universale.dmg"
  name "Studio PDF"
  desc "PDF editor with local OCR, signatures and document comparison"
  homepage "https://github.com/ElusoryLocket5/Studio-PDF-Public"

  auto_updates true
  depends_on macos: :ventura

  app "Studio PDF.app"
end
