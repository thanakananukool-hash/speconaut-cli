class Speconaut < Formula
  desc "Speconaut Customer CLI — 56 metered API tools, 5-cloud Vault, Directory V3 & MCP server"
  homepage "https://www.speconaut.com/cli/"
  version "0.4.0"
  license "Apache-2.0"

  on_macos do
    on_arm do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.4.0/speconaut-0.4.0-darwin-arm64.tar.gz"
      sha256 "204d3a49a242c3d9971d16777e8581715befbca126af68df99649c9681b068e3"
    end
    on_intel do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.4.0/speconaut-0.4.0-darwin-x86_64.tar.gz"
      sha256 "b72dace59a2995731dd3bc87c87789734e4d13134bc9f041e4837d6e6adf1890"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.4.0/speconaut-0.4.0-linux-arm64.tar.gz"
      sha256 "8e23237930e0fd915457e42c64b3d7adf8083cb539ac9f332121b2eff412a96b"
    end
    on_intel do
      url "https://github.com/thanakananukool-hash/speconaut-cli/releases/download/v0.4.0/speconaut-0.4.0-linux-x86_64.tar.gz"
      sha256 "0ba8e862a7f5e4e54826edd098ffb5e3ec2325786a7a07bd78c5306d50ebf35c"
    end
  end

  def install
    bin.install "speconaut"
  end

  test do
    assert_match "speconaut", shell_output("#{bin}/speconaut --version")
  end
end
