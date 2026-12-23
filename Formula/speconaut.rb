class Speconaut < Formula
  desc "Speconaut Customer CLI — 56 metered API tools, 5-cloud Vault, Directory V3 & MCP server"
  homepage "https://www.speconaut.com/cli/"
  version "0.3.0"
  license "Apache-2.0"

  on_macos do
    on_arm do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.3.0/speconaut-0.3.0-darwin-arm64.tar.gz"
      sha256 "4cf77f941b47cc9255f7427edf7bccff6c81dae3b5c69bf7cfc387947d9297ed"
    end
    on_intel do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.3.0/speconaut-0.3.0-darwin-x86_64.tar.gz"
      sha256 "3b0b4965dc2e9574b41fbff5587b2d907dc6dced73b74e01d7eda792040167b1"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.3.0/speconaut-0.3.0-linux-arm64.tar.gz"
      sha256 "f8b42b1700a7f149b3474e9012a6b3509652ed67f79c6c7eac50fa99414d630d"
    end
    on_intel do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.3.0/speconaut-0.3.0-linux-x86_64.tar.gz"
      sha256 "66a6bbbead07b94b6c6104f422eec5dad0bc14416012bb9856294eb231be6aa7"
    end
  end

  def install
    bin.install "speconaut"
  end

  test do
    assert_match "speconaut", shell_output("#{bin}/speconaut --version")
  end
end
