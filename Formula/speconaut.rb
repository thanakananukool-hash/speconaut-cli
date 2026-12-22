class Speconaut < Formula
  desc "Speconaut Customer CLI — 56 metered API tools, 5-cloud Vault, Directory V3 & MCP server"
  homepage "https://www.speconaut.com/docs/#cli"
  version "0.1.0"
  license "Apache-2.0"

  on_macos do
    on_arm do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.1.0/speconaut-0.1.0-darwin-arm64.tar.gz"
      sha256 "cb484410453d4671e530a1656e15de5310d0a14984218d6bd3388aed821371a7"
    end
    on_intel do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.1.0/speconaut-0.1.0-darwin-x86_64.tar.gz"
      sha256 "1b62087b4fb5223f69aa5c1303ef7ccfc9fef31df00c335e2e27af7f6f9686a6"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.1.0/speconaut-0.1.0-linux-arm64.tar.gz"
      sha256 "f57104fe5cd496b24cf2d762ab16400d8e6558725f2beacbb6765c30f1c6d32c"
    end
    on_intel do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.1.0/speconaut-0.1.0-linux-x86_64.tar.gz"
      sha256 "8040c7ec5ac2752e9eac4a533dabbec5a02321276e0a1ad4074086845d3dc4cd"
    end
  end

  def install
    bin.install "speconaut"
  end

  test do
    assert_match "speconaut", shell_output("#{bin}/speconaut --version")
  end
end
