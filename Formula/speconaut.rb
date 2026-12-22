class Speconaut < Formula
  desc "Speconaut Customer CLI — 56 metered API tools, 5-cloud Vault, Directory V3 & MCP server"
  homepage "https://www.speconaut.com/cli/"
  version "0.2.0"
  license "Apache-2.0"

  on_macos do
    on_arm do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.2.0/speconaut-0.2.0-darwin-arm64.tar.gz"
      sha256 "247260cd77aa4a92b6ab9cc307db617ef69f8566680221a39b5c4e887f67830c"
    end
    on_intel do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.2.0/speconaut-0.2.0-darwin-x86_64.tar.gz"
      sha256 "022f90b671942de09d49d4e1b2f04f7e8fa2ffc5a84aa39dd6d284e058858221"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.2.0/speconaut-0.2.0-linux-arm64.tar.gz"
      sha256 "452b84c3f210ec526ff7fda104c1d52e53b67d07147fd935a68c67b5a170aee5"
    end
    on_intel do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.2.0/speconaut-0.2.0-linux-x86_64.tar.gz"
      sha256 "6f6bff650218d0a8c9c807b456c5eba35943995bac2249e86c8fedf947a2e493"
    end
  end

  def install
    bin.install "speconaut"
  end

  test do
    assert_match "speconaut", shell_output("#{bin}/speconaut --version")
  end
end
