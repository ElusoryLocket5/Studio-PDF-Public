cask "studio-pdf" do
  version "3.0.2"
  sha256 "90cb61a7c430a8cc454c866ab5db72b0384b4706f2abbed0ecc2b5754b3b4616"

  url "https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v#{version}/Studio-PDF-#{version}-universale.dmg"
  name "Studio PDF"
  desc "PDF editor with local OCR, signatures and document comparison"
  homepage "https://github.com/ElusoryLocket5/Studio-PDF-Public"

  auto_updates true
  depends_on macos: :ventura

  app "Studio PDF.app"
end
