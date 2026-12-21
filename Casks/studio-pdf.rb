cask "studio-pdf" do
  version "2.9.1"
  sha256 "6c296d92d6ce5583fb14e87f61b00c4dac8faa1d31df5f0a356c9b1319c17833"

  url "https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v#{version}/Studio-PDF-#{version}-universale.dmg"
  name "Studio PDF"
  desc "PDF editor with local OCR, signatures and document comparison"
  homepage "https://github.com/ElusoryLocket5/Studio-PDF-Public"

  auto_updates true
  depends_on macos: :ventura

  app "Studio PDF.app"
end
