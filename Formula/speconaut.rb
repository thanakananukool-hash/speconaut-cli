class Speconaut < Formula
  desc "Speconaut Customer CLI — 56 metered API tools, 5-cloud Vault, Directory V3 & MCP server"
  homepage "https://www.speconaut.com/cli/"
  version "0.5.0"
  license "Apache-2.0"

  on_macos do
    on_arm do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.5.0/speconaut-0.5.0-darwin-arm64.tar.gz"
      sha256 "37905b435c3ec490fe05bc87a635541dcd8be26bd81af91f30d5ccb17d045343"
    end
    on_intel do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.5.0/speconaut-0.5.0-darwin-x86_64.tar.gz"
      sha256 "d6a7a5e955b290dd0fa5528f60c27e5ad359bb666e1f8931eab0a0e2e977baf4"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.5.0/speconaut-0.5.0-linux-arm64.tar.gz"
      sha256 "c1eb3d78469f5d3b3fde9e447f217c6685860f2cdd86beafe2488959f969a68c"
    end
    on_intel do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.5.0/speconaut-0.5.0-linux-x86_64.tar.gz"
      sha256 "8f07cdd86e95684356b114bda80bdf270ce2884ca64b988218bc96f026fe388e"
    end
  end

  def install
    bin.install "speconaut"
  end

  test do
    assert_match "speconaut", shell_output("#{bin}/speconaut --version")
  end
end
